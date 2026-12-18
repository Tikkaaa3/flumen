//! Plural forms: which of the Unicode (CLDR) plural categories a whole
//! number falls in, for each language, and the gettext `Plural-Forms`
//! header that numbers the same forms in the same order. Only whole
//! numbers are counted in the app, so a language's forms are the
//! categories a whole number can reach.

use super::Lang;

/// A CLDR plural category.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl Category {
    #[cfg(test)]
    pub fn name(self) -> &'static str {
        match self {
            Category::Zero => "zero",
            Category::One => "one",
            Category::Two => "two",
            Category::Few => "few",
            Category::Many => "many",
            Category::Other => "other",
        }
    }
}

use Category::*;

/// The forms a catalog of `lang` holds for a plural entry, in the order of
/// its `msgstr[n]`.
pub fn forms(lang: Lang) -> &'static [Category] {
    match lang {
        Lang::En | Lang::De | Lang::Nl | Lang::Tr | Lang::Hi | Lang::Pseudo => &[One, Other],
        Lang::Es | Lang::It | Lang::Fr | Lang::PtBr => &[One, Many, Other],
        Lang::Ru | Lang::Uk | Lang::Pl => &[One, Few, Many],
        Lang::Ar => &[Zero, One, Two, Few, Many, Other],
        Lang::Ko | Lang::ZhHans | Lang::ZhHant | Lang::Ja | Lang::Id | Lang::Vi => &[Other],
    }
}

/// The category `n` falls in, by CLDR's cardinal rules for whole numbers.
pub fn category(lang: Lang, n: u64) -> Category {
    let (n10, n100) = (n % 10, n % 100);
    let million = n != 0 && n.is_multiple_of(1_000_000);
    match lang {
        Lang::En | Lang::De | Lang::Nl | Lang::Tr | Lang::Pseudo => {
            if n == 1 {
                One
            } else {
                Other
            }
        }
        Lang::Hi => {
            if n <= 1 {
                One
            } else {
                Other
            }
        }
        Lang::Es | Lang::It => match n {
            1 => One,
            _ if million => Many,
            _ => Other,
        },
        Lang::Fr | Lang::PtBr => match n {
            0 | 1 => One,
            _ if million => Many,
            _ => Other,
        },
        Lang::Ru | Lang::Uk => {
            if n10 == 1 && n100 != 11 {
                One
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                Few
            } else {
                Many
            }
        }
        Lang::Pl => {
            if n == 1 {
                One
            } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                Few
            } else {
                Many
            }
        }
        Lang::Ar => match n {
            0 => Zero,
            1 => One,
            2 => Two,
            _ if (3..=10).contains(&n100) => Few,
            _ if (11..=99).contains(&n100) => Many,
            _ => Other,
        },
        Lang::Ko | Lang::ZhHans | Lang::ZhHant | Lang::Ja | Lang::Id | Lang::Vi => Other,
    }
}

/// The `msgstr[n]` a catalog of `lang` holds for `n`.
pub fn index(lang: Lang, n: u64) -> usize {
    let category = category(lang, n);
    forms(lang)
        .iter()
        .position(|each| *each == category)
        .unwrap_or(0)
}

/// The `Plural-Forms` header for `lang`, numbering `forms` in order, for
/// translation tools.
#[cfg(test)]
pub fn header(lang: Lang) -> &'static str {
    match lang {
        Lang::En | Lang::De | Lang::Nl | Lang::Tr | Lang::Pseudo => "nplurals=2; plural=(n != 1);",
        Lang::Hi => "nplurals=2; plural=(n > 1);",
        Lang::Es | Lang::It => {
            "nplurals=3; plural=(n == 1 ? 0 : n != 0 && n % 1000000 == 0 ? 1 : 2);"
        }
        Lang::Fr | Lang::PtBr => {
            "nplurals=3; plural=((n == 0 || n == 1) ? 0 : n != 0 && n % 1000000 == 0 ? 1 : 2);"
        }
        Lang::Ru | Lang::Uk => {
            "nplurals=3; plural=(n % 10 == 1 && n % 100 != 11 ? 0 : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2);"
        }
        Lang::Pl => {
            "nplurals=3; plural=(n == 1 ? 0 : n % 10 >= 2 && n % 10 <= 4 && (n % 100 < 12 || n % 100 > 14) ? 1 : 2);"
        }
        Lang::Ar => {
            "nplurals=6; plural=(n == 0 ? 0 : n == 1 ? 1 : n == 2 ? 2 : n % 100 >= 3 && n % 100 <= 10 ? 3 : n % 100 >= 11 ? 4 : 5);"
        }
        Lang::Ko | Lang::ZhHans | Lang::ZhHant | Lang::Ja | Lang::Id | Lang::Vi => {
            "nplurals=1; plural=0;"
        }
    }
}

/// Which numbers take each form, for the note at the top of a catalog.
#[cfg(test)]
pub fn examples(lang: Lang) -> Vec<String> {
    forms(lang)
        .iter()
        .enumerate()
        .map(|(i, category)| {
            let samples: Vec<String> = (0..=1_000_000u64)
                .filter(|n| *n <= 200 || n % 1_000_000 == 0)
                .filter(|n| self::category(lang, *n) == *category)
                .take(6)
                .map(|n| n.to_string())
                .collect();
            format!(
                "msgstr[{i}] is \"{}\": {}, ...",
                category.name(),
                samples.join(", ")
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CLDR's published integer samples for each category
    /// (unicode.org/cldr/charts/latest/supplemental/language_plural_rules),
    /// whole numbers only.
    fn samples(lang: Lang) -> Vec<(Category, Vec<u64>)> {
        let one_other = vec![(One, vec![1]), (Other, vec![0, 2, 3, 16, 100, 1000, 10000])];
        let romance = |one: Vec<u64>, other: Vec<u64>| {
            vec![
                (One, one),
                (Many, vec![1_000_000, 2_000_000, 10_000_000]),
                (Other, other),
            ]
        };
        match lang {
            Lang::En | Lang::De | Lang::Nl | Lang::Tr | Lang::Pseudo => one_other,
            Lang::Hi => vec![(One, vec![0, 1]), (Other, vec![2, 3, 17, 100, 1000])],
            Lang::Es | Lang::It => romance(vec![1], vec![0, 2, 16, 100, 1000, 1_000_001]),
            Lang::Fr | Lang::PtBr => romance(vec![0, 1], vec![2, 16, 100, 1000, 1_000_001]),
            Lang::Ru | Lang::Uk => vec![
                (One, vec![1, 21, 31, 41, 51, 61, 71, 81, 101, 1001]),
                (Few, vec![2, 3, 4, 22, 23, 24, 32, 33, 34, 42, 102, 1002]),
                (
                    Many,
                    vec![
                        0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 25, 100, 1000,
                    ],
                ),
            ],
            Lang::Pl => vec![
                (One, vec![1]),
                (Few, vec![2, 3, 4, 22, 23, 24, 32, 33, 34, 42, 102, 1002]),
                (
                    Many,
                    vec![
                        0, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 31, 100,
                        1000,
                    ],
                ),
            ],
            Lang::Ar => vec![
                (Zero, vec![0]),
                (One, vec![1]),
                (Two, vec![2]),
                (Few, vec![3, 4, 5, 6, 7, 8, 9, 10, 103, 104, 110, 1003]),
                (Many, vec![11, 12, 13, 26, 99, 111, 1011]),
                (Other, vec![100, 101, 102, 200, 201, 202, 300, 1000, 10000]),
            ],
            Lang::Ko | Lang::ZhHans | Lang::ZhHant | Lang::Ja | Lang::Id | Lang::Vi => {
                vec![(Other, vec![0, 1, 2, 15, 100, 1000])]
            }
        }
    }

    #[test]
    fn every_language_follows_the_published_rules() {
        for lang in Lang::ALL {
            for (category, numbers) in samples(lang) {
                for n in numbers {
                    assert_eq!(
                        super::category(lang, n),
                        category,
                        "{} {n} should be {}",
                        lang.code(),
                        category.name()
                    );
                }
            }
        }
    }

    /// The header's formula, worked out by hand for each language, picks the
    /// same form as the rules do.
    #[test]
    fn the_header_numbers_the_forms_as_the_rules_do() {
        fn by_header(lang: Lang, n: u64) -> usize {
            let (n10, n100) = (n % 10, n % 100);
            let million = n != 0 && n.is_multiple_of(1_000_000);
            match header(lang) {
                "nplurals=2; plural=(n != 1);" => usize::from(n != 1),
                "nplurals=2; plural=(n > 1);" => usize::from(n > 1),
                "nplurals=1; plural=0;" => 0,
                h if h.starts_with("nplurals=3; plural=(n == 1 ? 0 : n != 0") => {
                    if n == 1 {
                        0
                    } else if million {
                        1
                    } else {
                        2
                    }
                }
                h if h.starts_with("nplurals=3; plural=((n == 0 || n == 1)") => {
                    if n <= 1 {
                        0
                    } else if million {
                        1
                    } else {
                        2
                    }
                }
                h if h.starts_with("nplurals=3; plural=(n % 10 == 1") => {
                    if n10 == 1 && n100 != 11 {
                        0
                    } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                        1
                    } else {
                        2
                    }
                }
                h if h.starts_with("nplurals=3; plural=(n == 1 ? 0 : n % 10") => {
                    if n == 1 {
                        0
                    } else if (2..=4).contains(&n10) && !(12..=14).contains(&n100) {
                        1
                    } else {
                        2
                    }
                }
                h if h.starts_with("nplurals=6") => match n {
                    0 => 0,
                    1 => 1,
                    2 => 2,
                    _ if (3..=10).contains(&n100) => 3,
                    _ if n100 >= 11 => 4,
                    _ => 5,
                },
                other => panic!("no reading for {other}"),
            }
        }
        for lang in Lang::ALL {
            let nplurals: usize = header(lang)
                .trim_start_matches("nplurals=")
                .split(';')
                .next()
                .and_then(|n| n.parse().ok())
                .unwrap();
            assert_eq!(nplurals, forms(lang).len(), "{}", lang.code());
            for n in (0..=1200).chain([1_000_000, 2_000_000, 1_000_001]) {
                assert_eq!(by_header(lang, n), index(lang, n), "{} {n}", lang.code());
            }
        }
    }
}
