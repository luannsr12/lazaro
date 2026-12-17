//! Nomes seguros no destino.

const MAX_COMPONENT_UNITS: usize = 255;

fn is_reserved(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.len() == 4
        && stem.chars().nth(3).is_some_and(|c| c.is_ascii_digit()))
}

/// Trunca para no máximo `max` unidades UTF-16 sem partir caracteres.
fn truncate_units(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut units = 0;
    for c in s.chars() {
        let n = c.len_utf16();
        if units + n > max {
            break;
        }
        units += n;
        out.push(c);
    }
    out
}

/// Torna um nome válido no Windows: troca caracteres proibidos e de controle por `_`,
/// remove pontos/espaços finais, evita nomes reservados e limita o tamanho.
pub fn sanitize_component(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 0x20 || c == '\u{FFFD}' => '_',
            c => c,
        })
        .collect();
    while out.ends_with('.') || out.ends_with(' ') {
        out.pop();
    }
    if out.is_empty() || out == "." || out == ".." {
        out = "_".into();
    }
    if is_reserved(&out) {
        out.insert(0, '_');
    }
    if out.encode_utf16().count() > MAX_COMPONENT_UNITS {
        let (stem, ext) = split_ext(&out);
        let ext_units = ext.encode_utf16().count();
        if ext_units > 0 && ext_units < 32 {
            out = format!(
                "{}.{}",
                truncate_units(stem, MAX_COMPONENT_UNITS - ext_units - 1),
                ext
            );
        } else {
            out = truncate_units(&out, MAX_COMPONENT_UNITS);
        }
    }
    out
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, ext),
        _ => (name, ""),
    }
}

/// `a.jpg`, 2 → `a (2).jpg`.
pub fn with_counter(name: &str, n: u32) -> String {
    let (stem, ext) = split_ext(name);
    if ext.is_empty() {
        format!("{stem} ({n})")
    } else {
        format!("{stem} ({n}).{ext}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saneamento() {
        assert_eq!(sanitize_component("foto?.jpg"), "foto_.jpg");
        assert_eq!(sanitize_component("nome. . "), "nome");
        assert_eq!(sanitize_component("CON"), "_CON");
        assert_eq!(sanitize_component("con.txt"), "_con.txt");
        assert_eq!(sanitize_component("COM3.log"), "_COM3.log");
        assert_eq!(sanitize_component("COMPUTADOR.txt"), "COMPUTADOR.txt");
        assert_eq!(sanitize_component(""), "_");
        assert_eq!(sanitize_component(".."), "_");
        assert_eq!(sanitize_component("a\u{1}b"), "a_b");
        let long = format!("{}.jpeg", "x".repeat(400));
        let s = sanitize_component(&long);
        assert_eq!(s.encode_utf16().count(), 255);
        assert!(s.ends_with(".jpeg"));
    }

    #[test]
    fn contador() {
        assert_eq!(with_counter("a.jpg", 2), "a (2).jpg");
        assert_eq!(with_counter("LEIAME", 3), "LEIAME (3)");
        assert_eq!(with_counter(".gitignore", 2), ".gitignore (2)");
    }
}
