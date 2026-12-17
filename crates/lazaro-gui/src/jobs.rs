//! Trabalho em segundo plano: a janela nunca espera o disco.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lazaro_app::analyze::Part;
use lazaro_app::deep::{self, DeepEvent, DeepPlan, DeepProgress};
use lazaro_app::export::{self, Entry, Outcome, Phase, Target};
use lazaro_app::read::Reader;
use lazaro_app::{
    Analysis, AnalyzeOptions, Condition, Item, Kind, Location, OpenError, Stage, analyze, fmt,
};
use lazaro_io::Device;

use crate::com::{self, Pixels};
use crate::ffi::{HWND, PostMessageW, WM_APP};

/// Há mensagens na fila.
pub const WM_JOBS: u32 = WM_APP + 1;

#[derive(Debug, Clone)]
pub enum Source {
    Device(Device),
    Image(PathBuf),
}

/// Prévia do conteúdo de um arquivo, lida do disco na hora.
#[derive(Default)]
pub struct Preview {
    pub image: Option<Pixels>,
    pub text: Option<String>,
    pub hex: String,
    pub note: String,
}

pub enum Msg {
    Devices(Vec<Device>),
    Stage(Stage, u64, u64),
    Analyzed(Box<Result<(Arc<Location>, Analysis), OpenError>>),
    Deep(DeepEvent),
    DeepEnd(Result<DeepProgress, String>),
    Preview(u64, Box<Preview>),
    Thumb(u64, u32, Option<Pixels>),
    Saving(Phase, u64, u64),
    Saved(Result<Outcome, String>),
}

/// Caixa de correio da janela, usável de qualquer thread.
#[derive(Clone)]
pub struct Post {
    tx: Sender<Msg>,
    window: usize,
    pending: Arc<AtomicBool>,
}

impl Post {
    pub fn new(window: HWND) -> (Post, Receiver<Msg>) {
        let (tx, rx) = channel();
        let p = Post {
            tx,
            window: window as usize,
            pending: Arc::new(AtomicBool::new(false)),
        };
        (p, rx)
    }

    pub fn send(&self, m: Msg) {
        if self.tx.send(m).is_ok() && !self.pending.swap(true, Ordering::AcqRel) {
            // SAFETY: PostMessageW pode ser chamada de qualquer thread; sem ponteiros.
            unsafe {
                PostMessageW(self.window as HWND, WM_JOBS, 0, 0);
            }
        }
    }

    /// A janela vai ler a fila: o próximo envio precisa avisar de novo.
    pub fn taken(&self) {
        self.pending.store(false, Ordering::Release);
    }
}

/// Pedido de parada compartilhado com a tarefa.
#[derive(Clone, Default)]
pub struct Stop(Arc<AtomicBool>);

impl Stop {
    pub fn set(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// Deixa passar no máximo uma atualização a cada 40 ms (e sempre a última).
struct Pace(Option<Instant>);

impl Pace {
    fn ready(&mut self, last: bool) -> bool {
        if !last
            && self
                .0
                .is_some_and(|t| t.elapsed() < Duration::from_millis(40))
        {
            return false;
        }
        self.0 = Some(Instant::now());
        true
    }
}

/// Executa `f` noutra thread; um defeito interno vira a mensagem de `failed`.
fn spawn(post: &Post, f: impl FnOnce(&Post) + Send + 'static, failed: fn(String) -> Msg) {
    let post = post.clone();
    std::thread::spawn(move || {
        com::init_worker();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&post)));
        if r.is_err() {
            post.send(failed("erro interno inesperado".into()));
        }
    });
}

pub fn list_devices(post: &Post) {
    spawn(
        post,
        |p| p.send(Msg::Devices(lazaro_io::list_devices())),
        |_| Msg::Devices(Vec::new()),
    );
}

pub fn run_analysis(post: &Post, source: Source, stop: Stop) {
    spawn(
        post,
        move |p| {
            let r = open_and_analyze(p, &source, &stop);
            p.send(Msg::Analyzed(Box::new(r)));
        },
        |message| {
            Msg::Analyzed(Box::new(Err(OpenError {
                access_denied: false,
                message,
            })))
        },
    );
}

fn open_and_analyze(
    p: &Post,
    source: &Source,
    stop: &Stop,
) -> Result<(Arc<Location>, Analysis), OpenError> {
    let loc = match source {
        Source::Device(d) => Location::open_device(d)?,
        Source::Image(f) => Location::open_image(f)?,
    };
    let mut pace = Pace(None);
    let mut last = None;
    let opts = AnalyzeOptions {
        include_live: loc.is_shadow(),
    };
    let a = analyze(
        &loc,
        opts,
        &mut |s, d, t| {
            let new = last != Some(s);
            last = Some(s);
            if pace.ready(new || d == t) {
                p.send(Msg::Stage(s, d, t));
            }
        },
        &|| stop.is_set(),
    )
    .map_err(|message| OpenError {
        access_denied: false,
        message,
    })?;
    Ok((Arc::new(loc), a))
}

pub fn run_deep(post: &Post, loc: Arc<Location>, plan: DeepPlan, stop: Stop) {
    spawn(
        post,
        move |p| {
            let mut pace = Pace(None);
            let r = deep::run(
                loc.source(),
                &plan,
                loc.is_rotational(),
                &mut |e| {
                    let show = match &e {
                        DeepEvent::Progress(x) => pace.ready(x.done >= x.total),
                        _ => true,
                    };
                    if show {
                        p.send(Msg::Deep(e));
                    }
                },
                &|| stop.is_set(),
            );
            p.send(Msg::DeepEnd(r));
        },
        |m| Msg::DeepEnd(Err(m)),
    );
}

pub struct SaveJob {
    pub loc: Arc<Location>,
    pub parts: Vec<Part>,
    pub entries: Vec<Entry>,
    pub target: Target,
    pub to_memory: bool,
}

pub fn run_save(post: &Post, job: SaveJob, stop: Stop) {
    spawn(
        post,
        move |p| {
            let mut pace = Pace(None);
            let r = export::run(
                &job.loc,
                &job.parts,
                &job.entries,
                &job.target,
                job.to_memory,
                &mut |ph, d, t| {
                    if pace.ready(false) {
                        p.send(Msg::Saving(ph, d, t));
                    }
                },
                &|| stop.is_set(),
            );
            p.send(Msg::Saved(r));
        },
        |m| Msg::Saved(Err(m)),
    );
}

// ---------- prévias e miniaturas ----------

struct Want {
    ticket: u64,
    id: u32,
    item: Item,
    size: (u32, u32),
    loc: Arc<Location>,
    parts: Arc<[Part]>,
}

#[derive(Default)]
struct Queue {
    preview: Option<Want>,
    thumbs: Vec<Want>,
}

/// Lê conteúdo para mostrar. Só o pedido mais recente de prévia interessa; miniaturas são
/// atendidas da mais nova para a mais antiga.
pub struct Loader {
    shared: Arc<(Mutex<Queue>, Condvar)>,
}

impl Loader {
    pub fn new(post: &Post) -> Loader {
        let shared: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        for _ in 0..3 {
            let (shared, post) = (shared.clone(), post.clone());
            std::thread::spawn(move || {
                com::init_worker();
                loop {
                    work(&shared, &post);
                }
            });
        }
        Loader { shared }
    }

    #[allow(clippy::too_many_arguments)] // um pedido, só usado aqui
    pub fn ask(
        &self,
        thumb: bool,
        ticket: u64,
        id: u32,
        item: Item,
        size: (u32, u32),
        loc: Arc<Location>,
        parts: Arc<[Part]>,
    ) {
        let w = Want {
            ticket,
            id,
            item,
            size,
            loc,
            parts,
        };
        if let Ok(mut q) = self.shared.0.lock() {
            if thumb {
                q.thumbs.push(w);
            } else {
                q.preview = Some(w);
            }
        }
        self.shared.1.notify_one();
    }

    /// Esquece as miniaturas ainda não lidas.
    pub fn clear_thumbs(&self) {
        if let Ok(mut q) = self.shared.0.lock() {
            q.thumbs.clear();
        }
    }
}

fn work(shared: &(Mutex<Queue>, Condvar), post: &Post) {
    let (w, thumb) = {
        let Ok(mut q) = shared.0.lock() else { return };
        loop {
            if let Some(w) = q.preview.take() {
                break (w, false);
            }
            if let Some(w) = q.thumbs.pop() {
                break (w, true);
            }
            match shared.1.wait(q) {
                Ok(g) => q = g,
                Err(_) => return,
            }
        }
    };
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let reader = Reader::new(w.loc.source(), &w.parts);
        if thumb {
            let px = image_of(&reader, &w.item, w.size);
            Msg::Thumb(w.ticket, w.id, px)
        } else {
            Msg::Preview(w.ticket, Box::new(preview(&reader, &w.item, w.size)))
        }
    }));
    post.send(r.unwrap_or_else(|_| {
        if thumb {
            Msg::Thumb(w.ticket, w.id, None)
        } else {
            Msg::Preview(w.ticket, Box::default())
        }
    }));
}

/// Maior imagem lida para mostrar.
const MAX_IMAGE: u64 = 96 << 20;

fn image_of(r: &Reader, it: &Item, size: (u32, u32)) -> Option<Pixels> {
    if it.kind != Kind::Image || !it.condition.recoverable() || it.size > MAX_IMAGE {
        return None;
    }
    let (data, st) = r.head(it, it.size as usize).ok()?;
    if st.all_zero() {
        return None;
    }
    com::decode_image(&data, size.0, size.1)
}

fn preview(r: &Reader, it: &Item, size: (u32, u32)) -> Preview {
    let mut p = Preview::default();
    if !it.condition.recoverable() || it.size == 0 {
        return p;
    }
    let (head, st) = match r.head(it, 64 << 10) {
        Ok(x) => x,
        Err(e) => {
            p.note = format!("Não foi possível ler: {e}");
            return p;
        }
    };
    if st.all_zero() {
        p.note = "O começo deste arquivo só tem zeros.".into();
    }
    p.hex = fmt::hexdump(&head, 512);
    p.image = image_of(r, it, size);
    if p.image.is_none() {
        p.text = fmt::as_text(&head);
        if it.kind == Kind::Image && p.note.is_empty() {
            p.note = if it.condition == Condition::Doubtful {
                "O conteúdo não é uma imagem.".into()
            } else {
                "O Windows não consegue mostrar esta imagem.".into()
            };
        }
    } else if p.image.as_ref().is_some_and(|i| i.damaged) {
        p.note = "A imagem está cortada; esta é a parte que sobrou.".into();
    }
    p
}
