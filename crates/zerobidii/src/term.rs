//! Terminal output with a little color: `[green]OK[/]`, `[red]...[/red]`, `[dim]`, `[bold]`.

use std::io::IsTerminal;
use std::sync::LazyLock;

use regex::Regex;

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[(/?)(green|red|yellow|bold|dim)?\]").unwrap());

pub fn color_enabled() -> bool {
    std::env::var_os("NO_COLOR").is_none() && std::io::stdout().is_terminal()
}

/// Turn the markup into ANSI escapes (or strip it when colors are off).
pub fn render(msg: &str, color: bool) -> String {
    TAG.replace_all(msg, |c: &regex::Captures| {
        if !color {
            return String::new();
        }
        if &c[1] == "/" {
            return "\x1b[0m".into();
        }
        match c.get(2).map(|m| m.as_str()) {
            Some("green") => "\x1b[32m",
            Some("red") => "\x1b[31m",
            Some("yellow") => "\x1b[33m",
            Some("bold") => "\x1b[1m",
            Some("dim") => "\x1b[2m",
            _ => "",
        }
        .into()
    })
    .into_owned()
}

/// Print a line with markup.
pub fn say(msg: &str) {
    println!("{}", render(msg, color_enabled()));
}

/// Print a line with markup to stderr.
pub fn warn(msg: &str) {
    let color = std::env::var_os("NO_COLOR").is_none() && std::io::stderr().is_terminal();
    eprintln!("{}", render(msg, color));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup() {
        assert_eq!(render("[green]OK[/]  done [CHG]", false), "OK  done [CHG]");
        assert_eq!(render("[red]x[/red]", true), "\x1b[31mx\x1b[0m");
    }
}
