//! Names of profiles, and a few examples of what one can do for listening or for a microphone. The demo
//! shows them, and a profile that has one of their names is shown in the language of the program.

use crate::i18n::{Language, language};
use simpleeq_core::biquad::FilterKind::{self, *};
use simpleeq_core::bus::Kind;
use simpleeq_core::model::Profile;

/// One text in every language, in the order of `Language`.
type Words = [&'static str; Language::ALL.len()];

pub struct Preset {
    name: Words,
    /// Kind, frequency, gain and Q.
    bands: &'static [(FilterKind, f32, f32, f32)],
}

impl Preset {
    pub fn name(&self) -> &'static str {
        self.name[language() as usize]
    }

    pub fn profile(&self, kind: Kind) -> Profile {
        // A voice has plenty of room below the maximum, and turning it down would only hide the effect.
        let mut p = Profile { name: self.name().into(), auto_preamp: kind == Kind::Output, ..Default::default() };
        for (k, f, g, q) in self.bands {
            p.add_band(*k, *f, *g, *q);
        }
        p
    }
}

/// The only profile of a new user, an empty one.
pub fn first(kind: Kind) -> Profile {
    Profile { name: DEFAULT.into(), auto_preamp: kind == Kind::Output, ..Default::default() }
}

pub fn ready(kind: Kind) -> &'static [Preset] {
    match kind {
        Kind::Output => LISTENING,
        Kind::Input => MICROPHONE,
    }
}

const DEFAULT: &str = "Default";
const PROFILE: Words = ["Профіль", "Profile", "Профиль"];
const COPY: Words = [" (копія)", " (copy)", " (копия)"];

/// Name for the `n`th profile somebody starts from nothing.
pub fn numbered(n: usize) -> String {
    format!("{} {n}", PROFILE[language() as usize])
}

pub fn copy_of(name: &str) -> String {
    format!("{name}{}", COPY[language() as usize])
}

/// A profile keeps the name it was saved with. If that is one of ours, in whatever language,
/// it is shown in the language of the window; names people made up stay as they are.
pub fn shown(saved: &str) -> String {
    let ours = LISTENING.iter().chain(MICROPHONE).map(|p| &p.name).chain([&PROFILE]);
    for words in ours {
        for word in words {
            if let Some(end) = saved.strip_prefix(word).and_then(ending) {
                return format!("{}{end}", words[language() as usize]);
            }
        }
    }
    saved.into()
}

/// What SimpleEQ itself puts behind a name: numbers and "(copy)". `None` for anything else.
fn ending(mut rest: &str) -> Option<String> {
    let mut out = String::new();
    while !rest.is_empty() {
        if let Some(after) = COPY.iter().find_map(|c| rest.strip_prefix(c)) {
            out += COPY[language() as usize];
            rest = after;
            continue;
        }
        let digits = rest.strip_prefix(' ')?;
        let n = digits.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return None;
        }
        out += &rest[..=n];
        rest = &digits[n..];
    }
    Some(out)
}

static LISTENING: &[Preset] = &[
    Preset {
        name: ["Більше басу", "More bass", "Больше баса"],
        bands: &[(LowShelf, 90.0, 6.0, 0.7), (Peak, 250.0, -1.5, 1.0)],
    },
    Preset {
        name: ["Музика", "Music", "Музыка"],
        bands: &[(LowShelf, 70.0, 3.5, 0.7), (Peak, 800.0, -1.5, 0.7), (HighShelf, 7_000.0, 3.0, 0.7)],
    },
    Preset {
        name: ["Фільми", "Movies", "Фильмы"],
        bands: &[
            (LowShelf, 60.0, 2.0, 0.7),
            (Peak, 250.0, -2.0, 1.0),
            (Peak, 2_000.0, 2.5, 0.9),
            (Peak, 4_000.0, 1.5, 1.2),
        ],
    },
    Preset {
        name: ["Ігри: кроки", "Games: footsteps", "Игры: шаги"],
        bands: &[(LowShelf, 150.0, -4.0, 0.7), (Peak, 2_500.0, 4.0, 0.7), (HighShelf, 8_000.0, 1.5, 0.7)],
    },
    Preset {
        name: ["Чіткий голос", "Clear voice", "Чёткий голос"],
        bands: &[(HighPass, 80.0, 0.0, 0.7), (Peak, 300.0, -2.5, 1.0), (Peak, 3_000.0, 3.5, 0.9)],
    },
    Preset {
        name: ["Рок", "Rock", "Рок"],
        bands: &[(LowShelf, 90.0, 3.5, 0.7), (Peak, 450.0, -3.5, 0.8), (HighShelf, 3_500.0, 4.0, 0.7)],
    },
    Preset {
        name: ["Електроніка", "Electronic", "Электроника"],
        bands: &[(LowShelf, 80.0, 4.5, 0.7), (Peak, 700.0, -3.0, 0.7), (HighShelf, 4_500.0, 4.0, 0.7)],
    },
    Preset {
        name: ["Живий вокал", "Live vocals", "Живой вокал"],
        bands: &[(LowShelf, 100.0, -1.5, 0.7), (Peak, 2_000.0, 2.5, 0.7), (HighShelf, 10_000.0, 1.5, 0.7)],
    },
    Preset {
        name: ["М'який верх", "Soft highs", "Мягкий верх"],
        bands: &[(Peak, 3_500.0, -2.0, 0.8), (HighShelf, 8_000.0, -3.5, 0.7)],
    },
    Preset {
        name: ["Тихо ввечері", "Quiet evening", "Тихо вечером"],
        bands: &[(LowShelf, 110.0, 4.5, 0.7), (Peak, 1_000.0, -1.5, 0.6), (HighShelf, 8_000.0, 3.0, 0.7)],
    },
    Preset {
        name: ["Колонки ноутбука", "Laptop speakers", "Колонки ноутбука"],
        bands: &[
            (HighPass, 90.0, 0.0, 0.7),
            (Peak, 200.0, 3.0, 0.9),
            (Peak, 500.0, -2.0, 1.0),
            (Peak, 3_000.0, 2.0, 0.9),
            (HighShelf, 9_000.0, 3.0, 0.7),
        ],
    },
];

static MICROPHONE: &[Preset] = &[
    Preset {
        name: ["Без гулу", "No rumble", "Без гула"],
        bands: &[(HighPass, 85.0, 0.0, 0.7), (Notch, 50.0, 0.0, 8.0)],
    },
    Preset {
        name: ["Розбірливо", "Clear", "Разборчиво"],
        bands: &[(HighPass, 85.0, 0.0, 0.7), (Peak, 300.0, -3.0, 1.0), (Peak, 3_500.0, 3.0, 0.9)],
    },
    Preset {
        name: ["Подкаст", "Podcast", "Подкаст"],
        bands: &[
            (HighPass, 80.0, 0.0, 0.7),
            (Peak, 250.0, -2.0, 0.9),
            (Peak, 3_500.0, 2.5, 0.8),
            (HighShelf, 10_000.0, 1.5, 0.7),
        ],
    },
    Preset {
        name: ["Стрім", "Streaming", "Стрим"],
        bands: &[
            (HighPass, 90.0, 0.0, 0.7),
            (Peak, 300.0, -3.0, 1.0),
            (Peak, 4_000.0, 3.0, 0.9),
            (HighShelf, 9_000.0, 2.0, 0.7),
        ],
    },
    Preset {
        name: ["Радіо", "Radio", "Радио"],
        bands: &[
            (HighPass, 70.0, 0.0, 0.7),
            (LowShelf, 160.0, 3.0, 0.7),
            (Peak, 400.0, -3.0, 0.9),
            (HighShelf, 6_000.0, 3.0, 0.7),
        ],
    },
    Preset {
        name: ["Дзвінки", "Calls", "Звонки"],
        bands: &[
            (HighPass, 120.0, 0.0, 0.7),
            (Peak, 350.0, -3.0, 0.9),
            (Peak, 2_500.0, 3.0, 0.8),
            (LowPass, 9_000.0, 0.0, 0.7),
        ],
    },
    Preset {
        name: ["Низький голос", "Deep voice", "Низкий голос"],
        bands: &[(HighPass, 75.0, 0.0, 0.7), (Peak, 220.0, -3.0, 0.8), (Peak, 3_000.0, 2.5, 0.8)],
    },
    Preset {
        name: ["Високий голос", "High voice", "Высокий голос"],
        bands: &[
            (HighPass, 100.0, 0.0, 0.7),
            (Peak, 220.0, 2.0, 0.8),
            (Peak, 3_000.0, -1.5, 1.2),
            (HighShelf, 9_000.0, -1.0, 0.7),
        ],
    },
    Preset {
        name: ["Менше шипіння", "Less hiss", "Меньше шипения"],
        bands: &[(HighPass, 80.0, 0.0, 0.7), (Peak, 6_500.0, -4.0, 1.6), (HighShelf, 10_000.0, -1.5, 0.7)],
    },
    Preset {
        name: ["Гарнітура", "Headset", "Гарнитура"],
        bands: &[
            (HighPass, 110.0, 0.0, 0.7),
            (Peak, 220.0, 2.0, 0.8),
            (Peak, 800.0, -3.0, 1.1),
            (Peak, 3_500.0, 3.0, 0.8),
        ],
    },
    Preset {
        name: ["Далеко від мікрофона", "Far from the microphone", "Далеко от микрофона"],
        bands: &[(HighPass, 110.0, 0.0, 0.7), (Peak, 400.0, -4.0, 0.8), (Peak, 2_500.0, 2.5, 0.8)],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_profiles_are_gentle_and_complete() {
        for kind in Kind::ALL {
            let all = ready(kind);
            assert!(all.len() >= 10);
            for (i, preset) in all.iter().enumerate() {
                assert!(all[..i].iter().all(|other| other.name() != preset.name()), "{} is there twice", preset.name());
                assert!(preset.name.iter().all(|w| !w.is_empty()));
                let p = preset.profile(kind);
                assert_eq!(p.bands.len(), preset.bands.len());
                assert_eq!(p.auto_preamp, kind == Kind::Output);
                let mut same = p.clone();
                same.sanitize();
                assert_eq!(same, p, "{} has a value out of range", preset.name());
                let peak = p.peak_db(48_000.0);
                assert!(peak <= 7.0, "{} raises a frequency by {peak:.1} dB", preset.name());
            }
        }
    }

    #[test]
    fn our_names_follow_the_language_and_others_do_not() {
        let now = language() as usize;
        let ours: Vec<&Words> = LISTENING.iter().chain(MICROPHONE).map(|p| &p.name).collect();
        for (i, words) in ours.iter().enumerate() {
            for word in words.iter() {
                assert_eq!(shown(word), words[now]);
                assert_eq!(shown(&format!("{word} 12")), format!("{} 12", words[now]));
                for c in COPY {
                    assert_eq!(shown(&format!("{word} 2{c}{c}")), format!("{} 2{1}{1}", words[now], COPY[now]));
                }
                let elsewhere = ours[..i].iter().find(|o| o.contains(word));
                assert!(elsewhere.is_none(), "{word} means two things");
            }
        }
        assert_eq!(shown("Профіль 5"), numbered(5));
        assert_eq!(shown("Profile 5"), numbered(5));
        for own in ["", "Vocal", "Рокер", "Music for work", "Подкаст з Олею", "Радіо 2a", "Музика (моя)", " 5"]
        {
            assert_eq!(shown(own), own);
        }
    }
}
