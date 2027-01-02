use std::fmt::Display;

use rune::Label;
use rune_i18n::{I18n, Key, PluralKey, system_languages};

#[expect(
    unreachable_pub,
    clippy::unreadable_literal,
    reason = "the build script writes this file for any kind of crate"
)]
mod catalog {
    include!(concat!(env!("OUT_DIR"), "/i18n.rs"));
}

use catalog::{CATALOG, KEYS, PLURALS};

pub(crate) static I18N: I18n = I18n::new(&CATALOG);

macro_rules! say {
    ($key:literal) => {{
        const KEY: rune_i18n::Key = $crate::texts::key($key);
        $crate::texts::I18N.text(KEY)
    }};
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {{
        const KEY: rune_i18n::Key = $crate::texts::key($key);
        $crate::texts::I18N.format(KEY, &[$((stringify!($name), &$value)),+])
    }};
}

macro_rules! say_count {
    ($key:literal, $count:expr $(, $name:ident = $value:expr)* $(,)?) => {{
        const KEY: rune_i18n::PluralKey = $crate::texts::plural($key);
        $crate::texts::counted(KEY, $count, &[$((stringify!($name), &$value)),*])
    }};
}

pub(crate) use {say, say_count};

pub(crate) const fn key(name: &str) -> Key {
    Key::named(KEYS, name)
}

pub(crate) const fn plural(name: &str) -> PluralKey {
    PluralKey::named(PLURALS, name)
}

pub(crate) fn number(count: impl TryInto<i64>) -> String {
    I18N.integer(count.try_into().unwrap_or(i64::MAX))
}

pub(crate) fn counted(
    key: PluralKey,
    count: impl TryInto<u64>,
    others: &[(&str, &dyn Display)],
) -> String {
    let count = count.try_into().unwrap_or(u64::MAX);
    let shown = number(count);
    let mut arguments: Vec<(&str, &dyn Display)> = vec![("count", &shown)];
    arguments.extend(others);
    I18N.plural_format(key, count, &arguments)
}

pub(crate) fn speak(language: Option<&str>) {
    let locale = language
        .and_then(|id| I18N.find_locale(id))
        .unwrap_or_else(|| I18N.negotiate(system_languages().iter().map(String::as_str)));
    I18N.set_locale(locale);
    rune::labels::set_locale(I18N.info().tag());
}

pub(crate) fn name_menus() {
    rune::set_labels(|label| {
        let names = [
            (Label::Cut, say!("menu.cut")),
            (Label::Copy, say!("menu.copy")),
            (Label::Paste, say!("menu.paste")),
            (Label::SelectAll, say!("menu.select_all")),
            (Label::Undo, say!("menu.undo")),
            (Label::Redo, say!("menu.redo")),
            (Label::ContextMenu, say!("menu.title")),
        ];
        let name = names.into_iter().find(|(named, _)| *named == label);
        name.map(|(_, name)| name.to_owned())
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;

    use rune_i18n::{Part, parts};

    use super::*;

    const ENGLISH: &str = include_str!("../locales/app/en.json");
    const GERMAN: &str = include_str!("../locales/app/de.json");

    fn entries(catalog: &str) -> Vec<(&str, &str)> {
        let lines = catalog.lines().map(str::trim);
        lines.filter_map(|line| line.split_once("\": \"")).collect()
    }

    fn arguments(text: &str) -> BTreeSet<&str> {
        parts(text)
            .filter_map(|part| match part {
                Part::Arg(name) => Some(name),
                Part::Text(_) => None,
            })
            .collect()
    }

    #[test]
    fn every_text_is_translated_with_the_same_arguments() {
        let (english, german) = (entries(ENGLISH), entries(GERMAN));
        assert!(english.len() >= KEYS.len());
        assert_eq!(english.len(), german.len());
        for ((key, text), (translated, translation)) in english.into_iter().zip(german) {
            assert_eq!(key, translated);
            assert_eq!(arguments(text), arguments(translation), "{key}");
        }
    }

    #[test]
    fn every_text_is_used() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let sources: String = [root.clone(), root.join("viewer")]
            .iter()
            .flat_map(|folder| fs::read_dir(folder).unwrap())
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file())
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        let unused: Vec<_> = KEYS
            .iter()
            .map(|key| key.trim_end_matches(".one").trim_end_matches(".other"))
            .filter(|key| !sources.contains(&format!("\"{key}\"")))
            .collect();
        assert!(unused.is_empty(), "{unused:?}");
    }

    #[test]
    fn counts_follow_the_language() {
        speak(Some("en"));
        assert_eq!(say_count!("items", 1), "1 item");
        assert_eq!(say_count!("items", 1234), "1,234 items");
        speak(Some("de"));
        assert_eq!(say_count!("items", 1), "1 Element");
        assert_eq!(say_count!("items", 1234), "1.234 Elemente");
    }
}
