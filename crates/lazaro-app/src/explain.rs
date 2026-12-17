//! Explicações em linguagem comum: o que aconteceu com cada arquivo e o que esperar dele.

use crate::analyze::Analysis;
use crate::fmt;
use crate::kinds::type_label;
use crate::model::{Condition, Content, Item, Origin};

/// Pares (campo, valor) para o painel de detalhes.
pub fn facts(a: &Analysis, it: &Item) -> Vec<(&'static str, String)> {
    let mut v = vec![("Tipo", type_label(&it.name, it.kind))];
    if it.size == it.known_size || it.known_size == 0 {
        v.push(("Tamanho", fmt::size_exact(it.size)));
    } else if it.size == 0 {
        v.push(("Tamanho original", fmt::size_exact(it.known_size)));
    } else {
        v.push(("Tamanho disponível", fmt::size_exact(it.size)));
        v.push(("Tamanho original", fmt::size_exact(it.known_size)));
    }
    if let Some((w, h)) = it.dimensions {
        v.push(("Dimensões", format!("{w} × {h}")));
    }
    v.push(("Pasta", folder(a, it)));
    for (n, t) in [
        ("Modificado", it.modified),
        ("Criado", it.created),
        ("Acessado", it.accessed),
        ("Excluído", it.deleted_at),
    ] {
        if !t.is_zero() {
            v.push((n, fmt::date_time(t)));
        }
    }
    v.push(("Encontrado", origin(it).to_string()));
    let pieces = it.extents().iter().filter(|e| e.at.is_some()).count();
    if pieces > 1 {
        v.push(("Fragmentos", pieces.to_string()));
    }
    if let Some(at) = it.first_offset() {
        v.push(("Posição no disco", format!("{at} ({at:#x})")));
    }
    v.push(("Identificador", it.key.text(it.part)));
    v
}

pub fn folder(a: &Analysis, it: &Item) -> String {
    a.tree.path(it.node, &a.title)
}

fn origin(it: &Item) -> &'static str {
    match it.origin {
        Origin::FileSystem => "nos registros do sistema de arquivos",
        Origin::Rebuilt => "por registros auxiliares (o principal se perdeu)",
        Origin::NameTrace => "pela listagem da pasta",
        Origin::Content => "pelo conteúdo",
        Origin::OldFileSystem => "em registros de uma formatação anterior",
    }
}

/// Por que o arquivo está nesta condição.
pub fn reason(it: &Item, trims: bool) -> String {
    let n = &it.notes;
    let mut s = match it.condition {
        Condition::Existing => "O arquivo existe na unidade; pode ser copiado normalmente.".into(),
        Condition::Excellent if n.structure_ok => {
            "A estrutura do arquivo foi percorrida do começo ao fim e está íntegra.".into()
        }
        Condition::Excellent if matches!(it.content, Content::Inline(_)) => {
            "O conteúdo está guardado dentro do próprio registro e continua inteiro.".into()
        }
        Condition::Excellent => {
            "O espaço continua livre, tem dados e o começo é o esperado para este tipo.".into()
        }
        Condition::Good => "O espaço continua livre e tem dados.".into(),
        Condition::Partial if it.free_pct < 100 => format!(
            "{}% do espaço original ainda está livre; o resto já foi ocupado por outros \
             arquivos. O arquivo pode abrir com defeitos.",
            it.free_pct
        ),
        Condition::Partial if n.map_incomplete => {
            "Falta parte do mapa que diz onde o conteúdo estava. O que falta sai como zeros.".into()
        }
        Condition::Partial => "Parte do conteúdo já foi apagada ou está interrompida.".into(),
        Condition::Doubtful => "Há dados no lugar, mas o começo não é o deste tipo de arquivo. \
             Provavelmente pertencem a outro arquivo."
            .into(),
        Condition::Unchecked => "O conteúdo ainda não foi conferido.".to_string(),
        Condition::Erased if trims => "O SSD já apagou o conteúdo. Quando um arquivo é excluído, \
             o Windows avisa o SSD (comando TRIM) e ele zera o espaço. Nenhum programa recupera \
             isso; procure uma cópia em backup, nuvem ou outro aparelho."
            .into(),
        Condition::Erased => "O espaço que era deste arquivo só contém zeros.".into(),
        Condition::Overwritten => {
            "Todo o espaço que era deste arquivo já foi ocupado por outros.".into()
        }
        Condition::NameOnly => "Só restaram o nome e o tamanho. O registro que dizia onde o \
             conteúdo estava foi reaproveitado. A análise profunda pode achar o conteúdo, se ele \
             ainda existir."
            .into(),
        Condition::Empty => "O arquivo tinha 0 byte.".into(),
    };
    let mut add = |t: &str| {
        s.push(' ');
        s.push_str(t);
    };
    if n.name_matched {
        add("O nome foi identificado pelo tamanho exato do conteúdo.");
    }
    if n.chain_guessed {
        add(
            "A unidade não guarda a posição de todos os pedaços: se o arquivo estava fragmentado, \
             pode sair misturado.",
        );
    }
    if n.encrypted {
        add("Está criptografado pelo Windows (EFS): só abre com a chave do usuário original.");
    }
    if n.size_guessed {
        add("O tamanho exato se perdeu; pode haver sobras no fim.");
    }
    if n.name_damaged {
        add("A primeira letra do nome se perdeu.");
    }
    s
}

/// Resumo da análise: o que há, o que se perdeu e por quê.
pub fn summary(a: &Analysis) -> Vec<String> {
    let say = |n: u64, one: &str, many: &str| {
        let t = if n == 1 { one } else { many };
        t.replace("{}", &fmt::count(n))
    };
    let mut v = Vec::new();
    let by = a.by_condition();
    let sum = |f: &dyn Fn(Condition) -> bool| -> (u64, u64) {
        by.iter()
            .filter(|(c, _, _)| f(*c))
            .fold((0, 0), |t, (_, n, s)| (t.0 + n, t.1 + s))
    };
    let (ok, bytes) = sum(&|c| c.recoverable() && c != Condition::Existing);
    v.push(format!(
        "{} ({}).",
        say(
            ok,
            "{} arquivo apagado ainda tem conteúdo",
            "{} arquivos apagados ainda têm conteúdo"
        ),
        fmt::size(bytes)
    ));
    let (erased, _) = sum(&|c| c == Condition::Erased);
    if erased > 0 {
        v.push(if a.trims {
            say(
                erased,
                "{} foi zerado pelo SSD depois da exclusão (TRIM) e não tem volta.",
                "{} foram zerados pelo SSD depois da exclusão (TRIM) e não têm volta.",
            )
        } else {
            say(
                erased,
                "{} está em espaço que só contém zeros.",
                "{} estão em espaço que só contém zeros.",
            )
        });
    }
    let (over, _) = sum(&|c| c == Condition::Overwritten);
    if over > 0 {
        v.push(say(
            over,
            "{} já foi ocupado por outro arquivo.",
            "{} já foram ocupados por outros arquivos.",
        ));
    }
    let (names, _) = sum(&|c| c == Condition::NameOnly);
    if names > 0 {
        v.push(format!("De {} só restou o nome.", fmt::count(names)));
    }
    if a.report.unreadable > 0 {
        v.push(format!(
            "{} não puderam ser lidos: a unidade pode estar com defeito.",
            fmt::size(a.report.unreadable)
        ));
    }
    v.extend(a.report.notes.iter().cloned());
    v
}

/// O essencial em uma linha curta.
pub fn headline(a: &Analysis) -> String {
    let (mut ok, mut lost) = (0, 0);
    for (c, n, _) in a.by_condition() {
        match c {
            Condition::Existing | Condition::Empty => {}
            _ if c.recoverable() => ok += n,
            _ => lost += n,
        }
    }
    let lost = match lost {
        0 => String::new(),
        1 => " · 1 perdido".into(),
        n => format!(" · {} perdidos", fmt::count(n)),
    };
    format!("{} com conteúdo{lost}", fmt::count(ok))
}
