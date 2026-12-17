//! Construtores de arquivos sintéticos, um por formato.

use crate::Quality;
use crate::archive::{RAR4, RAR5, SEVENZ};
use crate::check::{crc_ogg, crc8_flac, crc16_flac, crc32, crc32c};
use crate::inflate::tests::deflate;

/// Gerador xorshift: reprodutível e sem dependência.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.next().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

pub struct Sample {
    pub ext: &'static str,
    pub data: Vec<u8>,
    pub quality: Quality,
    /// Um buraco de 1 KiB no miolo tem de ser percebido.
    pub detects_hole: bool,
    /// Bytes finais cuja troca o formato não permite perceber: o último quadro de um vídeo sem
    /// soma de verificação, ou enchimento que nem faz falta.
    pub blind: usize,
}

macro_rules! cat {
    ($($x:expr),* $(,)?) => {{
        let mut v: Vec<u8> = Vec::new();
        $( v.extend_from_slice(&$x[..]); )*
        v
    }};
}
pub(crate) use cat;

fn be(v: usize) -> [u8; 4] {
    (v as u32).to_be_bytes()
}
fn le(v: usize) -> [u8; 4] {
    (v as u32).to_le_bytes()
}
fn le2(v: usize) -> [u8; 2] {
    (v as u16).to_le_bytes()
}
fn be2(v: usize) -> [u8; 2] {
    (v as u16).to_be_bytes()
}
fn le8(v: usize) -> [u8; 8] {
    (v as u64).to_le_bytes()
}
fn be8(v: usize) -> [u8; 8] {
    (v as u64).to_be_bytes()
}
fn put(v: &mut [u8], at: usize, b: &[u8]) {
    v[at..at + b.len()].copy_from_slice(b);
}
fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

// ------------------------------------------------------------ imagens

pub fn base_jpg() -> Vec<u8> {
    include_bytes!("../../tests/amostras/base.jpg").to_vec()
}

/// JPEG com outra JPEG completa como miniatura no EXIF.
pub fn jpg_with_thumb() -> Vec<u8> {
    let b = include_bytes!("../../tests/amostras/prog.jpg").to_vec();
    let thumb = base_jpg();
    let tiff = cat!(b"II*\0", le(8), le2(0), le(0), thumb);
    let body = cat!(b"Exif\0\0", tiff);
    cat!(
        [0xFF, 0xD8, 0xFF, 0xE1],
        be2(body.len() + 2),
        body,
        b[2..].to_vec()
    )
}

fn chunk(ty: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let c = cat!(ty, body);
    cat!(be(body.len()), c, crc32(&c).to_be_bytes())
}

/// Bloco TIFF só com a data.
pub fn exif_date(date: &str) -> Vec<u8> {
    assert_eq!(date.len(), 19);
    cat!(
        b"MM\0*",
        be(8),
        be2(1),
        be2(0x132),
        be2(2),
        be(20),
        be(26),
        be(0),
        date.as_bytes(),
        [0u8]
    )
}

/// PNG com as duas datas possíveis, na ordem pedida.
pub fn png_dates(r: &mut Rng, exif_first: bool) -> Vec<u8> {
    let full = png(r, 3000);
    let at = crate::util::find(&full, b"tIME").unwrap() - 4;
    let (head, rest) = full.split_at(at);
    let (time, rest) = rest.split_at(19);
    let exif = chunk(b"eXIf", &exif_date("2018:07:08 09:10:11"));
    if exif_first {
        cat!(head, exif, time, rest)
    } else {
        cat!(head, time, exif, rest)
    }
}

pub fn png(r: &mut Rng, idat: usize) -> Vec<u8> {
    let ihdr = cat!(be(640), be(480), [8, 2, 0, 0, 0]);
    let mut v = cat!(
        crate::raster::PNG_SIG,
        chunk(b"IHDR", &ihdr),
        chunk(b"tEXt", "Title\0Pôr do sol".replace('ô', "o").as_bytes()),
        chunk(b"tIME", &[0x07, 0xE6, 5, 6, 7, 8, 9]),
    );
    for _ in 0..idat.div_ceil(3000) {
        v.extend(chunk(b"IDAT", &r.bytes(3000)));
    }
    cat!(v, chunk(b"IEND", b""))
}

fn bmp(r: &mut Rng) -> Vec<u8> {
    let (w, h) = (61usize, 40usize);
    let row = (w * 3).div_ceil(4) * 4;
    cat!(
        b"BM",
        le(54 + row * h),
        le(0),
        le(54),
        le(40),
        le(w),
        le(h),
        le2(1),
        le2(24),
        [0u8; 24],
        r.bytes(row * h)
    )
}

fn ico(r: &mut Rng) -> Vec<u8> {
    let dib = |n: usize, r: &mut Rng| {
        cat!(
            le(40),
            le(n),
            le(n * 2),
            le2(1),
            le2(32),
            [0u8; 24],
            r.bytes(n * n * 4 + n.div_ceil(32) * 4 * n)
        )
    };
    let (a, b) = (dib(16, r), dib(32, r));
    cat!(
        [0, 0, 1, 0, 2, 0],
        [16, 16, 0, 0, 1, 0, 32, 0],
        le(a.len()),
        le(38),
        [32, 32, 0, 0, 1, 0, 32, 0],
        le(b.len()),
        le(38 + a.len()),
        a,
        b
    )
}

fn psd(r: &mut Rng) -> Vec<u8> {
    let (w, h) = (50usize, 40usize);
    let mut counts = Vec::new();
    let mut body = Vec::new();
    for _ in 0..h * 3 {
        // trecho literal, repetição e nada (128), somando a largura
        let n = 1 + r.below(w - 2);
        let row = cat!([n as u8 - 1], r.bytes(n), [128, (257 - (w - n)) as u8, 7]);
        counts.extend(be2(row.len()));
        body.extend(row);
    }
    let res = cat!(b"8BIM", [0x04, 0x04, 0, 0], be(10), r.bytes(10));
    cat!(
        b"8BPS\0\x01\0\0\0\0\0\0\0\x03",
        be(h),
        be(w),
        be2(8),
        be2(3),
        be(0),
        be(res.len()),
        res,
        be(100),
        r.bytes(100),
        [0, 1],
        counts,
        body
    )
}

fn tiff(r: &mut Rng) -> Vec<u8> {
    // uma tira, depois o diretório: o caso comum
    let pixels = r.bytes(60 * 50);
    let ifd = 8 + pixels.len();
    let e = |tag: usize, ty: usize, v: usize| cat!(le2(tag), le2(ty), le(1), le(v));
    let date = ifd + 2 + 9 * 12 + 4;
    cat!(
        b"II*\0",
        le(ifd),
        pixels,
        le2(9),
        e(256, 3, 60),
        e(257, 3, 50),
        e(258, 3, 8),
        e(259, 3, 1),
        e(262, 3, 1),
        e(273, 4, 8),
        e(278, 3, 50),
        e(279, 4, 3000),
        cat!(le2(306), le2(2), le(20), le(date)),
        le(0),
        b"2019:12:31 23:59:58\0"
    )
}

/// CR2 mínimo: cabeçalho próprio, diretório antes dos dados e uma imagem JPEG.
fn cr2(r: &mut Rng) -> Vec<u8> {
    let data = r.bytes(5000);
    let e = |tag: usize, ty: usize, v: usize| cat!(le2(tag), le2(ty), le(1), le(v));
    let at = 16 + 2 + 5 * 12 + 4;
    cat!(
        b"II*\0",
        le(16),
        b"CR\x02\0",
        le(0),
        le2(5),
        e(256, 4, 5184),
        e(257, 4, 3456),
        e(259, 3, 6),
        e(273, 4, at),
        e(279, 4, data.len()),
        le(0),
        data
    )
}

fn webp(r: &mut Rng) -> Vec<u8> {
    let image = cat!(
        b"VP8 ",
        le(2010),
        [0x10, 0x02, 0, 0x9D, 1, 0x2A, 64, 0, 48, 0],
        r.bytes(2000)
    );
    let body = cat!(
        b"WEBPVP8X",
        le(10),
        [8, 0, 0, 0, 63, 0, 0, 47, 0, 0],
        image,
        b"EXIF",
        le(26),
        b"II*\0",
        le(8),
        le2(0),
        [0u8; 16]
    );
    cat!(b"RIFF", le(body.len()), body)
}

// ------------------------------------------------------------ ISO-BMFF

pub fn bx(ty: &[u8; 4], body: &[u8]) -> Vec<u8> {
    cat!(be(body.len() + 8), ty, body)
}

/// `moov` de uma trilha H.264 com quadros de tamanho `size`, um por pedaço.
pub fn moov(offsets: &[u64], size: usize) -> Vec<u8> {
    let mvhd = cat!([0u8; 4], be(3_700_000_000), [0u8; 92]);
    let mut tkhd = vec![0u8; 84];
    put(&mut tkhd, 12, &be(1));
    put(&mut tkhd, 76, &be(1920 << 16));
    put(&mut tkhd, 80, &be(1080 << 16));
    let mut entry = vec![0u8; 78];
    put(&mut entry, 24, &be2(1920));
    put(&mut entry, 26, &be2(1080));
    entry.extend(bx(b"avcC", &[1, 100, 0, 40, 0xFF, 0xE0, 0]));
    let stsd = cat!([0u8; 4], be(1), bx(b"avc1", &entry));
    let stsz = cat!(
        [0u8; 4],
        be(0),
        be(offsets.len()),
        be(size).repeat(offsets.len())
    );
    let stsc = cat!([0u8; 4], be(1), be(1), be(1), be(1));
    let co64: Vec<u8> = offsets.iter().flat_map(|o| o.to_be_bytes()).collect();
    let co64 = cat!([0u8; 4], be(offsets.len()), co64);
    let stbl = cat!(
        bx(b"stsd", &stsd),
        bx(b"stsz", &stsz),
        bx(b"stsc", &stsc),
        bx(b"co64", &co64)
    );
    let mdia = cat!(
        bx(b"hdlr", &cat!([0u8; 8], b"vide", [0u8; 13])),
        bx(b"minf", &bx(b"stbl", &stbl))
    );
    let name = bx(
        &[0xA9, b'n', b'a', b'm'],
        &bx(b"data", &cat!(be(1), be(0), "Férias".as_bytes())),
    );
    let meta = cat!([0u8; 4], bx(b"ilst", &name));
    bx(
        b"moov",
        &cat!(
            bx(b"mvhd", &mvhd),
            bx(b"trak", &cat!(bx(b"tkhd", &tkhd), bx(b"mdia", &mdia))),
            bx(b"udta", &bx(b"meta", &meta))
        ),
    )
}

pub fn ftyp(brand: &[u8; 4]) -> Vec<u8> {
    bx(b"ftyp", &cat!(brand, be(512), brand))
}

/// Quadro H.264 fictício: dois NAL cujos comprimentos somam `size`.
pub fn frame(r: &mut Rng, size: usize) -> Vec<u8> {
    cat!(be(2), [9, 0x10], be(size - 10), [0x65], r.bytes(size - 11))
}

pub fn mp4(r: &mut Rng, frames: usize, size: usize, moov_first: bool) -> Vec<u8> {
    let f = ftyp(b"isom");
    let media: Vec<u8> = (0..frames).flat_map(|_| frame(r, size)).collect();
    let skip = if moov_first {
        moov(&vec![0; frames], size).len()
    } else {
        0
    };
    let start = f.len() + skip + 8;
    let offs: Vec<u64> = (0..frames).map(|i| (start + i * size) as u64).collect();
    let m = moov(&offs, size);
    if moov_first {
        cat!(f, m, bx(b"mdat", &media))
    } else {
        cat!(f, bx(b"mdat", &media), m)
    }
}

/// CR3: as datas do EXIF vêm numa caixa da Canon, antes do `mvhd`.
fn cr3(r: &mut Rng) -> Vec<u8> {
    let size = 3000;
    let canon = bx(
        b"uuid",
        &cat!(
            [
                0x85, 0xC0, 0xB6, 0x87, 0x82, 0x0F, 0x11, 0xE0, 0x81, 0x11, 0xF4, 0xCE, 0x46, 0x2B,
                0x6A, 0x48
            ],
            bx(b"CMT1", &exif_date("2023:08:09 10:11:12"))
        ),
    );
    let build = |at: u64| {
        let m = moov(&[at], size);
        cat!(ftyp(b"crx "), bx(b"moov", &cat!(canon, m[8..].to_vec())))
    };
    let at = build(0).len() as u64 + 8;
    cat!(build(at), bx(b"mdat", &frame(r, size)))
}

fn mp4_fragmented(r: &mut Rng) -> Vec<u8> {
    let mvhd = bx(b"mvhd", &cat!([0u8; 4], be(3_700_000_000), [0u8; 92]));
    let trak = {
        let full = moov(&[], 100);
        let at = crate::util::find(&full, b"trak").unwrap() - 4;
        let n = u32::from_be_bytes(full[at..at + 4].try_into().unwrap()) as usize;
        full[at..at + n].to_vec()
    };
    let head = cat!(
        ftyp(b"iso5"),
        bx(b"moov", &cat!(mvhd, trak, bx(b"mvex", &[0u8; 8])))
    );
    let mut v = head;
    for i in 0..5 {
        // um fragmento de 5 quadros, com os tamanhos na lista
        let sizes = [400usize, 300, 350, 250, 700];
        let build = |off: usize| {
            let tfhd = bx(b"tfhd", &cat!(be(0x2_0000), be(1)));
            let list: Vec<u8> = sizes.iter().flat_map(|&n| be(n)).collect();
            let trun = bx(b"trun", &cat!(be(0x201), be(5), be(off), list));
            bx(
                b"moof",
                &cat!(
                    bx(b"mfhd", &cat!(be(0), be(i))),
                    bx(b"traf", &cat!(tfhd, trun))
                ),
            )
        };
        let n = build(0).len();
        v.extend(build(n + 8));
        let media: Vec<u8> = sizes.iter().flat_map(|&n| frame(r, n)).collect();
        v.extend(bx(b"mdat", &media));
    }
    cat!(v, bx(b"mfra", &bx(b"mfro", &cat!(be(0), be(24)))))
}

fn heic(r: &mut Rng) -> Vec<u8> {
    let exif = cat!(be(6), b"Exif\0\0", exif_date("2022:02:03 04:05:06"));
    let pixels = frame(r, 4000);
    let build = |at: usize| {
        let infe =
            |id: usize, ty: &[u8; 4]| bx(b"infe", &cat!([2, 0, 0, 0], be2(id), be2(0), ty, [0u8]));
        let iinf = cat!([0u8; 4], be2(2), infe(1, b"hvc1"), infe(2, b"Exif"));
        let item =
            |id: usize, off: usize, len: usize| cat!(be2(id), be2(0), be2(1), be(off), be(len));
        let iloc = cat!(
            [0u8; 4],
            [0x44, 0],
            be2(2),
            item(1, at, pixels.len()),
            item(2, at + pixels.len(), exif.len())
        );
        let ispe = bx(b"ispe", &cat!(be(0), be(4032), be(3024)));
        let meta = cat!(
            [0u8; 4],
            bx(b"hdlr", &cat!([0u8; 8], b"pict", [0u8; 13])),
            bx(b"iinf", &iinf),
            bx(b"iloc", &iloc),
            bx(b"iprp", &bx(b"ipco", &ispe))
        );
        cat!(ftyp(b"heic"), bx(b"meta", &meta))
    };
    let at = build(0).len() + 8;
    cat!(build(at), bx(b"mdat", &cat!(pixels, exif)))
}

// ------------------------------------------------------------ vídeo e áudio

fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
    cat!(id, (body.len() as u64 | 1 << 56).to_be_bytes(), body)
}

fn mkv(r: &mut Rng, webm: bool, known: bool) -> Vec<u8> {
    let head = el(
        &[0x1A, 0x45, 0xDF, 0xA3],
        &el(&[0x42, 0x82], if webm { b"webm" } else { b"matroska" }),
    );
    let video = el(
        &[0xE0],
        &cat!(el(&[0xB0], &be2(1280)), el(&[0xBA], &be2(720))),
    );
    let tracks = el(
        &[0x16, 0x54, 0xAE, 0x6B],
        &el(&[0xAE], &cat!(el(&[0x83], &[1]), video)),
    );
    let info = el(
        &[0x15, 0x49, 0xA9, 0x66],
        &cat!(
            el(&[0x7B, 0xA9], "Episódio 1".as_bytes()),
            el(&[0x44, 0x61], &be8(600_000_000_000_000_000))
        ),
    );
    let mut body = cat!(info, tracks);
    for i in 0..4 {
        let inner = cat!(
            el(&[0xE7], &[i]),
            el(&[0xA3], &r.bytes(1500)),
            el(&[0xA3], &r.bytes(900))
        );
        if known {
            body.extend(el(&[0x1F, 0x43, 0xB6, 0x75], &inner));
        } else {
            body.extend(cat!([0x1F, 0x43, 0xB6, 0x75, 0xFF], inner));
        }
    }
    if known {
        cat!(head, el(&[0x18, 0x53, 0x80, 0x67], &body))
    } else {
        cat!(
            head,
            [0x18, 0x53, 0x80, 0x67, 1, 255, 255, 255, 255, 255, 255, 255],
            body
        )
    }
}

fn riff(form: &[u8; 4], body: &[u8]) -> Vec<u8> {
    cat!(b"RIFF", le(body.len() + 4), form, body)
}
fn ck(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = cat!(id, le(body.len()), body);
    if body.len() % 2 == 1 {
        v.push(0);
    }
    v
}

fn avi(r: &mut Rng) -> Vec<u8> {
    let mut avih = vec![0u8; 56];
    put(&mut avih, 32, &le(640));
    put(&mut avih, 36, &le(360));
    let hdrl = ck(b"LIST", &cat!(b"hdrl", ck(b"avih", &avih)));
    let mut movi = |n: usize| {
        let f: Vec<u8> = (0..n)
            .flat_map(|i| ck(b"00dc", &r.bytes(700 + i)))
            .collect();
        ck(b"LIST", &cat!(b"movi", f))
    };
    let first = riff(b"AVI ", &cat!(hdrl, movi(6), ck(b"idx1", &[7u8; 96])));
    cat!(first, riff(b"AVIX", &movi(3)))
}

fn wav(r: &mut Rng, wide: bool) -> Vec<u8> {
    let data = r.bytes(5000);
    let fmt = cat!(le2(1), le2(2), le(44_100), le(176_400), le2(4), le2(16));
    let info = ck(
        b"LIST",
        &cat!(
            b"INFO",
            ck(b"INAM", b"Gravacao 1\0"),
            ck(b"ICRD", b"2020-05-06")
        ),
    );
    if !wide {
        return riff(b"WAVE", &cat!(ck(b"fmt ", &fmt), ck(b"data", &data), info));
    }
    let rest = cat!(ck(b"fmt ", &fmt), b"data", le(0xFFFF_FFFF), data, info);
    let total = 4 + 36 + rest.len();
    let ds64 = cat!(le8(total), le8(5000), le8(1250), le(0));
    cat!(b"RF64", le(0xFFFF_FFFF), b"WAVE", ck(b"ds64", &ds64), rest)
}

fn asf(r: &mut Rng) -> Vec<u8> {
    const FILE: [u8; 16] = [
        0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0, 0xC0, 0x0C, 0x20, 0x53, 0x65,
    ];
    const STREAM: [u8; 16] = [
        0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0, 0xC0, 0x0C, 0x20, 0x53, 0x65,
    ];
    const VIDEO: [u8; 16] = [
        0xC0, 0xEF, 0x19, 0xBC, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
    ];
    const DATA: [u8; 16] = [
        0x36, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0, 0xAA, 0, 0x62, 0xCE, 0x6C,
    ];
    let packets: Vec<u8> = (0..12).flat_map(|_| cat!([0x82], r.bytes(499))).collect();
    let stream = cat!(
        STREAM,
        le8(90),
        VIDEO,
        [0u8; 38],
        le(320),
        le(240),
        [0u8; 4]
    );
    let head = 30 + 104 + stream.len();
    let total = head + 50 + packets.len();
    let file = cat!(
        FILE,
        le8(104),
        [0u8; 16],
        le8(total),
        132_000_000_000_000_000u64.to_le_bytes(),
        le8(12),
        [0u8; 24],
        le(2),
        le(500),
        le(500),
        le(0)
    );
    cat!(
        crate::video::ASF_HEADER,
        le8(head),
        le(2),
        [1, 2],
        file,
        stream,
        DATA,
        le8(50 + packets.len()),
        [0u8; 26],
        packets
    )
}

fn flv(r: &mut Rng) -> Vec<u8> {
    let mut v = cat!(b"FLV\x01\x05", be(9), be(0));
    let mut tag = |ty: u8, ts: usize, body: &[u8]| {
        v.extend(cat!(
            [ty],
            be(body.len())[1..].to_vec(),
            be(ts)[1..].to_vec(),
            [0u8; 4],
            body,
            be(body.len() + 11)
        ));
    };
    tag(
        18,
        0,
        &cat!(
            b"\x02\0\x0aonMetaData\x08",
            be(1),
            [0, 5],
            b"width",
            [0],
            320f64.to_be_bytes()
        ),
    );
    for i in 0..10 {
        tag(9, i * 40, &cat!([0x17, 1], r.bytes(400)));
    }
    tag(9, 400, &[0x17, 2, 0, 0, 0]);
    v
}

fn mpeg_ps(r: &mut Rng) -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..20u8 {
        let seq = if i == 0 {
            cat!([0, 0, 1, 0xB3, 0x2D, 0x02, 0x40])
        } else {
            Vec::new()
        };
        let body = cat!([0x80, 0, 0], seq, r.bytes(2000 - seq.len()));
        v.extend(cat!(
            [0, 0, 1, 0xBA, 0x44, i, 0x04, 0, 0x04, 0x01, 0, 0, 3, 0xF8],
            [0, 0, 1, 0xE0],
            be2(body.len()),
            body
        ));
    }
    cat!(v, [0, 0, 1, 0xB9])
}

pub fn mpeg_ts(r: &mut Rng, packets: usize) -> Vec<u8> {
    (0..packets)
        .flat_map(|i| {
            if i % 50 == 0 {
                cat!([0x47, 0x40, 0, 0x10, 0, 0, 0xB0, 0x0D], r.bytes(180))
            } else {
                cat!(
                    [0x47, 1, (i % 2) as u8, 0x10 | (i % 16) as u8],
                    r.bytes(184)
                )
            }
        })
        .collect()
}

fn mp3(r: &mut Rng) -> Vec<u8> {
    let title = cat!([1, 0xFF, 0xFE], utf16("Canção"));
    let tag = cat!(b"TIT2", be(title.len()), [0, 0], title, [0u8; 200]);
    let n = tag.len();
    let mut v = cat!(b"ID3\x03\0\0", [0, 0, (n >> 7) as u8, (n & 127) as u8], tag);
    for _ in 0..40 {
        v.extend(cat!([0xFF, 0xFB, 0x90, 0x00], r.bytes(413)));
    }
    cat!(v, b"TAG", [b' '; 125])
}

fn flac(_: &mut Rng) -> Vec<u8> {
    include_bytes!("../../tests/amostras/som.flac").to_vec()
}

/// FLAC de quadros constantes com total de amostras zerado (gravação em fluxo).
fn flac_stream() -> Vec<u8> {
    let info = cat!(
        be2(4096),
        be2(4096),
        [0u8; 6],
        (44_100u64 << 44 | 1 << 41 | 15 << 36).to_be_bytes(),
        [0u8; 16]
    );
    let mut v = cat!(b"fLaC\x80\0\0\x22", info);
    for i in 0..60u8 {
        let mut f = vec![0xFF, 0xF8, 0xC9, 0x18, i];
        f.push(f.iter().fold(0, |c, &b| crc8_flac(c, b)));
        f.extend([0, 0x12, i, 0, 0x34, i]);
        let c = f.iter().fold(0, |c, &b| crc16_flac(c, b));
        f.extend(c.to_be_bytes());
        v.extend(f);
    }
    v
}

fn ogg(r: &mut Rng) -> Vec<u8> {
    let mut v = Vec::new();
    let n = 8;
    for i in 0..n {
        let data = match i {
            0 => cat!(b"OpusHead\x01\x02", [0u8; 9]),
            1 => cat!(b"OpusTags", le(3), b"abc", le(1), le(12), b"TITLE=Sinal."),
            _ => r.bytes(1000),
        };
        let mut lace = vec![255u8; data.len() / 255];
        lace.push((data.len() % 255) as u8);
        let flags = match i {
            0 => 2,
            _ if i == n - 1 => 4,
            _ => 0,
        };
        let mut p = cat!(
            b"OggS\0",
            [flags],
            le8(i * 960),
            le(0xABCD),
            le(i),
            le(0),
            [lace.len() as u8],
            lace,
            data
        );
        let c = crc_ogg(0, &p);
        put(&mut p, 22, &c.to_le_bytes());
        v.extend(p);
    }
    v
}

fn midi(r: &mut Rng) -> Vec<u8> {
    let mut v = cat!(b"MThd", be(6), be2(1), be2(2), be2(480));
    for _ in 0..2 {
        let t = cat!([0, 0xFF, 3, 4], b"Solo", r.bytes(300), [0, 0xFF, 0x2F, 0]);
        v.extend(cat!(b"MTrk", be(t.len()), t));
    }
    v
}

// ------------------------------------------------------------ documentos

/// PDF com tabela clássica; `updates` acrescenta atualizações incrementais.
pub fn pdf(r: &mut Rng, updates: usize) -> Vec<u8> {
    pdf_dated(r, updates, "D:20210203040506-03'00'")
}

pub fn pdf_dated(r: &mut Rng, updates: usize, date: &str) -> Vec<u8> {
    let mut v = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offs = Vec::new();
    let mut obj = |v: &mut Vec<u8>, body: &[u8]| {
        offs.push(v.len());
        let n = offs.len();
        v.extend(cat!(format!("{n} 0 obj\n").as_bytes(), body, b"\nendobj\n"));
    };
    obj(&mut v, b"<</Type/Catalog/Pages 2 0 R>>");
    obj(&mut v, b"<</Type/Pages/Count 0/Kids[]>>");
    obj(
        &mut v,
        format!("<</Title(Contrato \\(final\\))/CreationDate({date})>>").as_bytes(),
    );
    for _ in 0..6 {
        let s = r.bytes(900);
        obj(&mut v, &cat!(b"<</Length 900>>stream\n", s, b"\nendstream"));
    }
    let at = v.len();
    v.extend(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).bytes());
    for o in &offs {
        v.extend(format!("{o:010} 00000 n \n").bytes());
    }
    v.extend(format!("trailer\n<</Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n").bytes());
    for _ in 0..updates {
        let o = v.len();
        v.extend(b"2 0 obj\n<</Type/Pages/Count 0/Kids[]>>\nendobj\n");
        let at = v.len();
        v.extend(
            format!("xref\n2 1\n{o:010} 00000 n \ntrailer\n<</Prev 1>>\nstartxref\n{at}\n%%EOF\n")
                .bytes(),
        );
    }
    v
}

fn rtf() -> Vec<u8> {
    cat!(
        b"{\\rtf1\\ansi{\\info{\\title Ata da reuniao}}{\\*\\x\\bin5 }}{{\\}",
        b"texto \\{ solto \\} \\par\n".repeat(80),
        b"}"
    )
}

/// OLE2 com setores de 512 bytes, um fluxo grande e o resumo na mini FAT.
///
/// `fat_last` põe a FAT depois do conteúdo, como faz o Word; no começo, nada confere o fim.
pub fn ole(r: &mut Rng, stream: &str, fat_last: bool) -> Vec<u8> {
    let content = {
        let mut c = r.bytes(5120);
        put(&mut c, 0, &[0xEC, 0xA5]);
        c
    };
    let title = b"Proposta\0\0\0\0";
    let summary = {
        let mut s = vec![0u8; 48];
        put(&mut s, 0, &[0xFE, 0xFF]);
        put(&mut s, 24, &le(1));
        put(&mut s, 44, &le(48));
        s.extend(cat!(
            le(0),
            le(2),
            cat!(le(1), le(24)),
            cat!(le(2), le(32)),
            cat!(le(2), le(1252)),
            cat!(le(30), le(title.len()), title)
        ));
        s.resize(192, 0);
        s
    };
    // setores: 0 FAT (ou vazio), 1 diretório, 2 mini FAT, 3 mini fluxo, 4..=13 conteúdo, 14 FAT
    let mut fat = vec![0xFFFF_FFFFu32; 128];
    let fat_at = if fat_last { 14 } else { 0 };
    fat[fat_at] = 0xFFFF_FFFD;
    fat[1] = 0xFFFF_FFFE;
    fat[2] = 0xFFFF_FFFE;
    fat[3] = 0xFFFF_FFFE;
    for (i, f) in fat.iter_mut().enumerate().take(13).skip(4) {
        *f = i as u32 + 1;
    }
    fat[13] = 0xFFFF_FFFE;
    let mut mini = vec![0xFFFF_FFFFu32; 128];
    mini[0] = 1;
    mini[1] = 2;
    mini[2] = 0xFFFF_FFFE;
    let words = |v: &[u32]| -> Vec<u8> { v.iter().flat_map(|x| x.to_le_bytes()).collect() };
    let dir = |name: &str, ty: u8, start: usize, size: usize| {
        let mut e = vec![0u8; 128];
        let n = utf16(name);
        put(&mut e, 0, &n);
        put(&mut e, 64, &le2(n.len() + 2));
        e[66] = ty;
        put(&mut e, 116, &le(start));
        put(&mut e, 120, &le(size));
        e
    };
    let mut head = vec![0u8; 512];
    put(&mut head, 0, &crate::ole::MAGIC);
    put(&mut head, 24, &[0x3E, 0, 3, 0, 0xFE, 0xFF, 9, 0, 6, 0]);
    put(&mut head, 44, &le(1));
    put(&mut head, 48, &le(1));
    put(&mut head, 56, &le(4096));
    put(&mut head, 60, &le(2));
    put(&mut head, 64, &le(1));
    put(&mut head, 68, &le(0xFFFF_FFFE));
    head[76..].fill(0xFF);
    put(&mut head, 76, &le(fat_at));
    let mut mini_stream = summary;
    mini_stream.resize(512, 0);
    let table = words(&fat);
    cat!(
        head,
        if fat_last {
            vec![0u8; 512]
        } else {
            table.clone()
        },
        dir("Root Entry", 5, 3, 192),
        dir(stream, 2, 4, 5120),
        dir("\u{5}SummaryInformation", 2, 0, 192),
        [0u8; 128],
        words(&mini),
        mini_stream,
        content,
        if fat_last { table } else { Vec::new() }
    )
}

/// ZIP com as entradas dadas: (nome, conteúdo, comprimir, usar descritor).
pub fn zip(entries: &[(&str, &[u8], bool, bool)]) -> Vec<u8> {
    let mut v = Vec::new();
    let mut cd = Vec::new();
    for (name, data, pack, streamed) in entries {
        let at = v.len();
        let body = if *pack { deflate(data) } else { data.to_vec() };
        let crc = crc32(data).to_le_bytes();
        let sizes = cat!(le(body.len()), le(data.len()));
        let flags = le2(if *streamed { 8 } else { 0 });
        let method = le2(if *pack { 8 } else { 0 });
        let when = cat!(le2(0x6000), le2(45 << 9 | 3 << 5 | 4));
        let known = if *streamed {
            vec![0u8; 12]
        } else {
            cat!(crc, sizes)
        };
        v.extend(cat!(
            b"PK\x03\x04",
            le2(20),
            flags,
            method,
            when,
            known,
            le2(name.len()),
            le2(0),
            name.as_bytes(),
            body
        ));
        if *streamed {
            v.extend(cat!(b"PK\x07\x08", crc, sizes));
        }
        cd.extend(cat!(
            b"PK\x01\x02",
            le2(20),
            le2(20),
            flags,
            method,
            when,
            crc,
            sizes,
            le2(name.len()),
            [0u8; 12],
            le(at),
            name.as_bytes()
        ));
    }
    let at = v.len();
    cat!(
        v,
        cd,
        b"PK\x05\x06",
        [0u8; 4],
        le2(entries.len()),
        le2(entries.len()),
        le(cd.len()),
        le(at),
        le2(0)
    )
}

/// DOCX com uma foto JPEG inteira dentro, sem compressão.
pub fn docx(text: &[u8]) -> Vec<u8> {
    docx_dated(text, "2024-01-02T03:04:05Z")
}

pub fn docx_dated(text: &[u8], created: &str) -> Vec<u8> {
    let photo = base_jpg();
    let core = format!(
        "<p><dc:title>Relatório</dc:title>\
        <dcterms:created xsi:type=\"x\">{created}</dcterms:created></p>"
    );
    zip(&[
        ("[Content_Types].xml", b"<Types/>", true, false),
        ("word/document.xml", text, true, true),
        ("word/media/image1.jpg", &photo, false, false),
        ("docProps/core.xml", core.as_bytes(), true, false),
    ])
}

// ------------------------------------------------------------ compactados

fn rar4(r: &mut Rng) -> Vec<u8> {
    let block = |ty: u8, flags: usize, body: &[u8], data: &[u8]| {
        let h = cat!([ty], le2(flags), le2(7 + body.len()), body);
        cat!((crc32(&h) as u16).to_le_bytes(), h, data)
    };
    let data = r.bytes(4000);
    let file = cat!(
        le(data.len()),
        le(9000),
        [2],
        le(0),
        le(0),
        [29, 0x33],
        le2(5),
        le(0x20),
        b"a.bin"
    );
    cat!(
        RAR4,
        block(0x73, 0, &[0u8; 6], b""),
        block(0x74, 0x8000, &file, &data),
        block(0x7B, 0x4000, b"", b"")
    )
}

fn rar5(r: &mut Rng) -> Vec<u8> {
    let vint = |mut n: usize| {
        let mut v = Vec::new();
        while n > 127 {
            v.push(n as u8 | 0x80);
            n >>= 7;
        }
        v.push(n as u8);
        v
    };
    let block = |body: &[u8], data: &[u8]| {
        let h = cat!(vint(body.len()), body);
        cat!(crc32(&h).to_le_bytes(), h, data)
    };
    let data = r.bytes(5000);
    let file = cat!([2, 2], vint(data.len()), [0, 1, 1, 0, 0, 5], b"a.bin");
    cat!(
        RAR5,
        block(&[1, 0, 0], b""),
        block(&file, &data),
        block(&[5, 0, 0], b"")
    )
}

fn sevenz(r: &mut Rng) -> Vec<u8> {
    let data = r.bytes(6000);
    let index = r.bytes(120);
    let start = cat!(
        le8(data.len()),
        le8(index.len()),
        crc32(&index).to_le_bytes()
    );
    cat!(
        SEVENZ,
        [0, 4],
        crc32(&start).to_le_bytes(),
        start,
        data,
        index
    )
}

fn cab(r: &mut Rng) -> Vec<u8> {
    let sum = |b: &[u8], seed: u32| {
        let mut s = seed;
        let mut it = b.chunks_exact(4);
        for c in it.by_ref() {
            s ^= u32::from_le_bytes(c.try_into().unwrap());
        }
        s ^ it.remainder().iter().fold(0, |a, &b| a << 8 | u32::from(b))
    };
    let mut blocks = Vec::new();
    for n in [2000usize, 1501] {
        let d = r.bytes(n);
        let sizes = cat!(le2(n), le2(32768));
        blocks.extend(cat!(sum(&sizes, sum(&d, 0)).to_le_bytes(), sizes, d));
    }
    let file = cat!(le(40_000), le(0), [0u8; 8], b"a.txt\0");
    let data_at = 36 + 8 + file.len();
    cat!(
        b"MSCF",
        le(0),
        le(data_at + blocks.len()),
        le(0),
        le(44),
        le(0),
        [3, 1],
        le2(1),
        le2(1),
        le2(0),
        [0u8; 4],
        le(data_at),
        le2(2),
        le2(1),
        file,
        blocks
    )
}

fn tar(r: &mut Rng) -> Vec<u8> {
    let mut v = Vec::new();
    for (name, n) in [("a.bin", 3000usize), ("pasta/b.bin", 512)] {
        let mut h = vec![0u8; 512];
        put(&mut h, 0, name.as_bytes());
        put(&mut h, 100, b"0000644\0");
        put(&mut h, 124, format!("{n:011o}\0").as_bytes());
        put(&mut h, 136, b"14000000000\0");
        h[156] = b'0';
        put(&mut h, 257, b"ustar\x0000");
        h[148..156].fill(b' ');
        let s: u32 = h.iter().map(|&b| u32::from(b)).sum();
        put(&mut h, 148, format!("{s:06o}\0 ").as_bytes());
        let mut d = r.bytes(n);
        d.resize(n.div_ceil(512) * 512, 0);
        v.extend(cat!(h, d));
    }
    v.resize(v.len() + 1024, 0);
    v.resize(v.len().div_ceil(10_240) * 10_240, 0);
    v
}

pub fn gzip(data: &[u8]) -> Vec<u8> {
    cat!(
        [0x1F, 0x8B, 8, 8],
        le(1_600_000_000),
        [0, 3],
        b"notas.txt\0",
        deflate(data),
        crc32(data).to_le_bytes(),
        le(data.len())
    )
}

// ------------------------------------------------------------ discos

pub fn iso(r: &mut Rng) -> Vec<u8> {
    let blocks = 30usize;
    let mut v = vec![0u8; 16 * 2048];
    let mut d = vec![0u8; 2048];
    put(&mut d, 0, b"\x01CD001\x01");
    put(&mut d, 40, b"MEU_DISCO                       ");
    put(&mut d, 80, &cat!(le(blocks), be(blocks)));
    put(&mut d, 128, &cat!(le2(2048), be2(2048)));
    put(&mut d, 813, b"2020010203040500\xF4"); // -12 quartos de hora: UTC-3
    v.extend(d);
    v.extend(r.bytes((blocks - 17) * 2048));
    v
}

fn vhd(r: &mut Rng) -> Vec<u8> {
    let mut foot = vec![0u8; 512];
    put(&mut foot, 0, b"conectix");
    put(&mut foot, 12, &be(0x0001_0000));
    put(&mut foot, 16, &be8(512));
    put(&mut foot, 60, &be(3));
    let s: u32 = foot.iter().map(|&b| u32::from(b)).sum();
    put(&mut foot, 64, &(!s).to_be_bytes());
    let mut dynamic = vec![0u8; 1024];
    put(&mut dynamic, 0, b"cxsparse");
    put(&mut dynamic, 16, &be8(1536));
    put(&mut dynamic, 28, &be(4));
    put(&mut dynamic, 32, &be(1 << 16));
    let mut table = vec![0xFFu8; 512];
    put(&mut table, 4, &be(4));
    // um bloco: mapa (512) + 64 KiB
    cat!(foot, dynamic, table, [0xFFu8; 512], r.bytes(1 << 16), foot)
}

fn vhdx(r: &mut Rng) -> Vec<u8> {
    const MB: usize = 1 << 20;
    let mut v = vec![0u8; 4 * MB];
    put(&mut v, 0, b"vhdxfile");
    let mut regi = vec![0u8; 65536];
    put(&mut regi, 0, b"regi");
    put(&mut regi, 8, &le(2));
    let region =
        |id: usize, off: usize, len: usize| cat!(le(id), [0u8; 12], le8(off), le(len), le(1));
    put(&mut regi, 16, &region(0x2DC2_7766, 2 * MB, MB));
    put(&mut regi, 48, &region(0x8B7C_A206, 3 * MB, MB));
    let c = crc32c(&regi);
    put(&mut regi, 4, &c.to_le_bytes());
    put(&mut v, 192 * 1024, &regi);
    let head = cat!(b"head", [0u8; 64], le(MB), le8(MB));
    put(&mut v, 64 * 1024, &head);
    let m = 3 * MB;
    put(&mut v, m, &cat!(b"metadata", le2(0), le2(3)));
    let item = |id: usize, off: usize| cat!(le(id), [0u8; 12], le(off), le(8), [0u8; 8]);
    put(&mut v, m + 32, &item(0xCAA1_6737, 65536));
    put(&mut v, m + 64, &item(0x2FA5_4224, 65544));
    put(&mut v, m + 96, &item(0x8141_BF1D, 65552));
    put(
        &mut v,
        m + 65536,
        &cat!(le(MB), le(0), le8(3 * MB), le(512)),
    );
    // blocos 0 e 2 presentes, em 5 MB e 4 MB
    put(
        &mut v,
        2 * MB,
        &cat!(le8(5 * MB + 6), le8(0), le8(4 * MB + 6)),
    );
    v.extend(r.bytes(2 * MB));
    v
}

fn wim(r: &mut Rng) -> Vec<u8> {
    let body = r.bytes(5000);
    let table = r.bytes(200);
    let xml = cat!([0xFF, 0xFE], utf16("<WIM><TOTALBYTES>1</TOTALBYTES></WIM>"));
    let res = |size: usize, off: usize| cat!(le8(size), le8(off), le8(size));
    let mut h = vec![0u8; 208];
    put(&mut h, 0, b"MSWIM\0\0\0");
    put(&mut h, 8, &cat!(le(208), le(0x10D00)));
    put(&mut h, 48, &res(table.len(), 208 + body.len()));
    put(&mut h, 72, &res(xml.len(), 208 + body.len() + table.len()));
    cat!(h, body, table, xml)
}

fn pst(r: &mut Rng) -> Vec<u8> {
    let mut v = r.bytes(20 * 1024);
    v[..1024].fill(0);
    put(&mut v, 0, b"!BDN");
    put(&mut v, 8, b"SM\x17\0");
    let n = v.len();
    put(&mut v, 184, &cat!(le8(n), le8(0x4400)));
    put(&mut v, 0x4400 + 496, &[0x84, 0x84]);
    v
}

// ------------------------------------------------------------ programas e outros

pub fn pe(r: &mut Rng) -> Vec<u8> {
    let mut v = vec![0u8; 512];
    put(&mut v, 0, b"MZ");
    put(&mut v, 0x3C, &le(0x80));
    put(
        &mut v,
        0x80,
        &cat!(
            b"PE\0\0",
            le2(0x8664),
            le2(1),
            [0u8; 12],
            le2(240),
            le2(0x22)
        ),
    );
    let o = 0x98;
    put(&mut v, o, &le2(0x20B));
    put(&mut v, o + 60, &le(512));
    put(&mut v, o + 68, &le2(3));
    put(&mut v, o + 108, &le(16));
    let code = r.bytes(4096);
    put(
        &mut v,
        o + 240,
        &cat!(b".text\0\0\0", le(4000), le(4096), le(4096), le(512)),
    );
    v.extend(code);
    // assinatura digital no fim
    let at = v.len();
    put(&mut v, o + 112 + 32, &cat!(le(at), le(264)));
    v.extend(cat!(le(264), le2(0x200), le2(2), r.bytes(256)));
    let mut sum: u64 = v
        .chunks(2)
        .map(|c| u64::from(c[0]) | u64::from(*c.get(1).unwrap_or(&0)) << 8)
        .sum();
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    let total = sum as usize + v.len();
    put(&mut v, o + 64, &le(total));
    v
}

fn sqlite(r: &mut Rng) -> Vec<u8> {
    let mut v = r.bytes(8 * 1024);
    put(&mut v, 0, b"SQLite format 3\0");
    put(&mut v, 16, &[4, 0, 1, 1, 0, 64, 32, 32]);
    put(&mut v, 28, &be(8));
    v[100] = 13;
    v
}

fn lnk(r: &mut Rng) -> Vec<u8> {
    let mut h = vec![0u8; 76];
    put(&mut h, 0, &crate::program::LNK);
    put(&mut h, 20, &le(1 | 4 | 0x80));
    cat!(
        h,
        le2(300),
        r.bytes(300),
        le2(4),
        utf16("Nota"),
        cat!(le(96), le(0xA000_0003), r.bytes(88)),
        le(0)
    )
}

fn ttf(r: &mut Rng) -> Vec<u8> {
    let tags = [b"cmap", b"glyf", b"head", b"loca", b"maxp"];
    let mut body = Vec::new();
    let mut dir = Vec::new();
    for t in tags {
        let d = r.bytes(400);
        let mut z = d.clone();
        if t == b"head" {
            z[8..12].fill(0);
        }
        let s = z.chunks(4).fold(0u32, |a, c| {
            a.wrapping_add(u32::from_be_bytes(c.try_into().unwrap()))
        });
        let off = 12 + tags.len() * 16 + body.len();
        dir.extend(cat!(t, s.to_be_bytes(), be(off), be(400)));
        body.extend(d);
    }
    cat!([0, 1, 0, 0], be2(5), be2(64), be2(2), be2(16), dir, body)
}

/// Um exemplar de cada formato.
pub fn all() -> Vec<Sample> {
    use Quality::{Complete, Declared};
    let r = &mut Rng(0x1234_5678_9ABC_DEF1);
    let text: Vec<u8> = (0..3000u32)
        .flat_map(|i| format!("<w:p>linha {}</w:p>", i.wrapping_mul(7919)).into_bytes())
        .collect();
    let mut v = Vec::new();
    let mut add = |ext, quality, detects_hole, data| {
        v.push(Sample {
            ext,
            data,
            quality,
            detects_hole,
            blind: match ext {
                "mkv" => 900,
                "avi" => 710,
                "wmv" => 500,
                "wma" => 5974,
                "tar" => 5632,
                "pst" => 3072,
                _ => 0,
            },
        })
    };
    let file = |b: &[u8]| b.to_vec();
    add("jpg", Complete, true, base_jpg());
    add(
        "jpg",
        Complete,
        true,
        file(include_bytes!("../../tests/amostras/prog.jpg")),
    );
    add("jpg", Complete, false, jpg_with_thumb());
    add("png", Complete, true, png(r, 12_000));
    add(
        "gif",
        Complete,
        true,
        file(include_bytes!("../../tests/amostras/foto.gif")),
    );
    add("bmp", Declared, false, bmp(r));
    add("ico", Declared, false, ico(r));
    add("psd", Complete, false, psd(r));
    add("tif", Complete, false, tiff(r));
    add(
        "tif",
        Complete,
        false,
        file(include_bytes!("../../tests/amostras/lzw.tif")),
    );
    add("cr2", Declared, false, cr2(r));
    add("webp", Complete, false, webp(r));
    add(
        "webp",
        Declared,
        false,
        file(include_bytes!("../../tests/amostras/foto.webp")),
    );
    add(
        "avif",
        Declared,
        false,
        file(include_bytes!("../../tests/amostras/foto.avif")),
    );
    add("heic", Complete, false, heic(r));
    add("mp4", Complete, true, mp4(r, 40, 300, false));
    add("mp4", Complete, true, mp4(r, 40, 300, true));
    add("mp4", Complete, true, mp4_fragmented(r));
    add("cr3", Declared, false, cr3(r));
    add(
        "m4a",
        Complete,
        false,
        file(include_bytes!("../../tests/amostras/som.m4a")),
    );
    add("mkv", Complete, true, mkv(r, false, true));
    add("webm", Declared, true, mkv(r, true, false));
    add("avi", Complete, true, avi(r));
    add("wmv", Complete, false, asf(r));
    add(
        "wma",
        Complete,
        false,
        file(include_bytes!("../../tests/amostras/som.wma")),
    );
    add("flv", Complete, true, flv(r));
    add("mpg", Declared, false, mpeg_ps(r));
    add("ts", Declared, false, mpeg_ts(r, 300));
    add("mp3", Complete, true, mp3(r));
    add(
        "mp3",
        Declared,
        false,
        file(include_bytes!("../../tests/amostras/som.mp3")),
    );
    add("wav", Complete, false, wav(r, false));
    add("wav", Complete, false, wav(r, true));
    add("flac", Complete, true, flac(r));
    add("flac", Declared, false, flac_stream());
    add("opus", Complete, true, ogg(r));
    add("mid", Complete, false, midi(r));
    add("pdf", Complete, false, pdf(r, 0));
    add("pdf", Complete, false, pdf(r, 2));
    add("rtf", Complete, true, rtf());
    add("doc", Complete, false, ole(r, "WordDocument", true));
    add("ole", Declared, false, ole(r, "Coisa", false));
    add("docx", Complete, true, docx(&text));
    let bin = r.bytes(6000);
    add(
        "zip",
        Complete,
        true,
        zip(&[
            ("a.bin", &bin, false, true),
            ("vazio", b"", false, true),
            (
                "dentro.zip",
                &zip(&[("x", &bin, false, false)]),
                false,
                true,
            ),
        ]),
    );
    add("rar", Complete, false, rar4(r));
    add("rar", Complete, false, rar5(r));
    add("7z", Complete, false, sevenz(r));
    add("cab", Complete, true, cab(r));
    add("tar", Complete, false, tar(r));
    add("gz", Complete, true, gzip(&cat!(text, bin)));
    add("iso", Declared, false, iso(r));
    add("vhd", Complete, false, vhd(r));
    add("vhdx", Declared, false, vhdx(r));
    add("wim", Complete, false, wim(r));
    add("pst", Complete, false, pst(r));
    add("exe", Complete, false, pe(r));
    add("sqlite", Declared, false, sqlite(r));
    add("lnk", Complete, false, lnk(r));
    add("ttf", Complete, false, ttf(r));
    v
}
