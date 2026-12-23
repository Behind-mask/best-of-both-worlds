//! The emojis this computer's emoji font can draw, by category, and searching them.

use emojis::Group;

pub struct Emoji {
    pub text: &'static str,
    pub name: &'static str,
    group: Group,
    /// Lowercase words from the name, the shortcodes and WORDS, with the place in WORDS'
    /// list (OTHER for the rest): of equal matches, the best known come first.
    words: Vec<(String, usize)>,
}

const OTHER: usize = 100;

/// (category, title, icon)
pub const GROUPS: [(Group, &str, &str); 9] = [
    (Group::SmileysAndEmotion, "Smileys", "face-smile"),
    (Group::PeopleAndBody, "People", "avatar-default"),
    (Group::AnimalsAndNature, "Animals & Nature", "emoji-nature"),
    (Group::FoodAndDrink, "Food & Drink", "emoji-food"),
    (Group::Activities, "Activities", "emoji-activities"),
    (Group::TravelAndPlaces, "Travel & Places", "emoji-travel"),
    (Group::Objects, "Objects", "emoji-objects"),
    (Group::Symbols, "Symbols", "emoji-symbols"),
    (Group::Flags, "Flags", "emoji-flags"),
];

/// Everyday words that are in neither an emoji's name nor its shortcodes.
const WORDS: &[(&str, &str)] = &[
    ("lol haha funny laugh", "😂🤣😆😄😹"),
    ("happy glad", "😀😃😄😁😊🙂😺"),
    ("sad unhappy", "😢😭😞😔🙁😿💔"),
    ("cry tears", "😢😭😿🥲"),
    ("love", "😍🥰😘💕💖💗🫶"),
    ("angry mad", "😠😡🤬👿"),
    ("shocked wow omg", "😱😲😮🤯"),
    ("cool", "😎🆒"),
    ("think hmm", "🤔🧐"),
    ("tired sleepy bored", "😴🥱😪😫"),
    ("sick ill", "🤒🤢🤮🤧😷"),
    ("ok yes good agree", "👍👌✅🆗"),
    ("no bad disagree", "👎❌🚫🙅"),
    ("thanks thank please pray", "🙏"),
    ("hi hello bye wave", "👋"),
    ("done check tick", "✅✔️☑️"),
    ("wrong delete cross", "❌✖️"),
    ("party celebrate congrats congratulations", "🎉🥳🎊🎂🍾🥂👏"),
    ("birthday", "🎂🎉🎁🎈"),
    ("hot lit", "🔥🥵🌶️"),
    ("cold freezing", "🥶❄️⛄"),
    ("money cash rich", "💰💵🤑💸💳"),
    ("strong gym", "💪🏋️"),
    ("idea", "💡"),
    ("shrug whatever", "🤷"),
    ("facepalm", "🤦"),
    ("fingers crossed luck", "🤞🍀"),
    ("work office", "💼🏢👷💻"),
    ("computer laptop", "💻🖥️⌨️"),
    ("mail email", "📧✉️📨"),
    ("call phone", "📞📱☎️🤙"),
    ("food hungry", "🍔🍕🍽️😋🤤"),
    ("drink", "🍺🍻🍷🥤☕"),
    ("coffee", "☕"),
    ("car", "🚗🚙🏎️"),
    ("flight travel", "✈️🧳"),
    ("home", "🏠🏡"),
    ("time late", "⏰⌛⏳🕐"),
    ("warning danger careful", "⚠️☢️🚨"),
    ("ship launch", "🚀"),
    ("bug", "🐛🐞"),
    ("important", "❗‼️⭐📌"),
];

fn split(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(|w| w.to_lowercase())
}

/// The same emoji with or without its "draw as a picture" mark.
fn bare(s: &str) -> String {
    s.replace('\u{fe0f}', "")
}

/// How many characters into `list` the emoji is.
fn place(list: &str, e: &str) -> Option<usize> {
    let (list, e) = (bare(list), bare(e));
    // not as a part of a longer, joined one
    let found = list.match_indices(&e).find(|(i, _)| {
        let i = *i;
        let rest = &list[i + e.len()..];
        !rest.starts_with('\u{200d}') && !list[..i].ends_with('\u{200d}')
    });
    found.map(|(i, _)| list[..i].chars().count())
}

/// Google's emojis when they are installed: rounded and without outlines, the nearest to
/// Apple's. Otherwise whatever emoji font there is.
pub fn font(size: i32) -> pango::FontDescription {
    pango::FontDescription::from_string(&format!("Noto Color Emoji, emoji {size}"))
}

/// Every emoji `ctx`'s fonts can draw as one picture.
pub fn load(ctx: &pango::Context) -> Vec<Emoji> {
    let layout = pango::Layout::new(ctx);
    layout.set_font_description(Some(&font(20)));
    let width = |s: &str| {
        layout.set_text(s);
        layout.pixel_size().0
    };
    let one = width("😀");
    let drawable = |s: &str| {
        let w = width(s);
        // not in the font: an empty box, or its parts side by side
        layout.unknown_glyphs_count() == 0 && w * 10 <= one * 14
    };
    all().into_iter().filter(|e| drawable(e.text)).collect()
}

fn all() -> Vec<Emoji> {
    emojis::iter()
        .map(|e| {
            let mut words: Vec<_> = split(e.name()).map(|w| (w, OTHER)).collect();
            e.shortcodes().for_each(|s| words.extend(split(s).map(|w| (w, OTHER))));
            for (w, list) in WORDS {
                if let Some(n) = place(list, e.as_str()) {
                    words.extend(split(w).map(|w| (w, n)));
                }
            }
            Emoji { text: e.as_str(), name: e.name(), group: e.group(), words }
        })
        .collect()
}

pub fn in_group(all: &[Emoji], g: Group) -> Vec<usize> {
    (0..all.len()).filter(|i| all[*i].group == g).collect()
}

/// Emojis matching every typed word, best first.
pub fn search(all: &[Emoji], query: &str) -> Vec<usize> {
    let q: Vec<String> = split(query).collect();
    if q.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<((usize, usize), usize)> = Vec::new();
    for (i, e) in all.iter().enumerate() {
        // per word: 0 the whole word, 1 its start, 2 somewhere inside
        let score = q.iter().try_fold((0, 0), |sum, q| {
            e.words
                .iter()
                .filter_map(|(w, n)| match w.find(q.as_str()) {
                    Some(0) if w.len() == q.len() => Some((0, *n)),
                    Some(0) => Some((1, *n)),
                    Some(_) if q.len() > 2 => Some((2, *n)),
                    _ => None,
                })
                .min()
                .map(|s| (sum.0 + s.0, sum.1 + s.1))
        });
        if let Some(s) = score {
            found.push((s, i));
        }
    }
    found.sort();
    found.into_iter().map(|(_, i)| i).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn top(q: &str, n: usize) -> Vec<&'static str> {
        let all = all();
        search(&all, q).into_iter().take(n).map(|i| all[i].text).collect()
    }

    #[test]
    fn finds_by_name_and_everyday_words() {
        assert_eq!(top("lol", 1), ["😂"]);
        assert_eq!(top("ok", 1), ["👍"]);
        assert!(top("thumbs up", 1).contains(&"👍"));
        assert!(top("thanks", 1).contains(&"🙏"));
        assert!(top("rocket", 1).contains(&"🚀"));
        assert!(top("heart", 60).contains(&"❤️"));
        assert_eq!(top("done", 1), ["✅"]);
        assert!(top("zzzzqq", 1).is_empty());
        assert!(top("  ", 1).is_empty());
    }

    #[test]
    fn every_emoji_has_a_category() {
        let all = all();
        let n: usize = GROUPS.iter().map(|g| in_group(&all, g.0).len()).sum();
        assert_eq!(n, all.len());
    }
}
