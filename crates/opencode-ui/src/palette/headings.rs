/// Built-in `rune-highlights` languages whose lexers can emit `title` (`Syntax::Heading`).
static HEADING_LANGS: &[&str] = &[
    "adoc",
    "asciidoc",
    "beancount",
    "cucumber",
    "feature",
    "gherkin",
    "latex",
    "markdown",
    "md",
    "mdc",
    "mdx",
    "mediawiki",
    "org",
    "restructuredtext",
    "rst",
    "tex",
    "typ",
    "typst",
    "wiki",
    "wikitext",
];

pub fn lang_can_emit_heading(lang: Option<&str>) -> bool {
    let Some(lang) = lang.map(str::trim_ascii) else {
        return false;
    };
    HEADING_LANGS.iter().any(|&k| k.eq_ignore_ascii_case(lang))
}
