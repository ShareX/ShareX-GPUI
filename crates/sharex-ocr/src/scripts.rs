//! The writing systems the main recognition model has no letters for. It leaves such words out ("Настройки: 1920" reads
//! as ": 1920") or spells them with unsure lookalikes ("Готово" as "ΓoToBO"), so a line with an unread stretch or an
//! unsure letter is read again with the model of each of these scripts, and the words of its own script are put into the
//! line.

use std::path::{Path, PathBuf};

use crate::recognizer::{ReadChar, Reading, TextRecognizer};

pub(crate) struct Script {
    model_name: &'static str,
    has_letter: fn(char) -> bool,
    /// Whether one letter can be a word on its own ("네"). A single letter of another script can be an icon.
    has_one_letter_words: bool,
}

const CYRILLIC: Script = Script {
    model_name: crate::CYRILLIC_MODEL.name,
    has_letter: |c| matches!(c, '\u{400}'..='\u{52f}'),
    has_one_letter_words: false,
};

/// Whole syllables only: loose parts of them (ㅁ, ㅇ, ㅣ) are what icons and lines look like.
const KOREAN: Script =
    Script { model_name: crate::KOREAN_MODEL.name, has_letter: |c| matches!(c, '\u{ac00}'..='\u{d7a3}'), has_one_letter_words: true };

const SCRIPTS: [Script; 2] = [CYRILLIC, KOREAN];

/// A line gets words of a script only when one of them is read at least this surely, so an icon or a word of an unknown
/// script does not. Fewer distinct letters have to be surer.
const MIN_WORD_SCORE: f32 = 0.8;
const MIN_SHORT_WORD_SCORE: f32 = 0.9;
const MIN_LETTER_SCORE: f32 = 0.95;
/// Two models place the same character at most this far apart, in line heights.
const SAME_PLACE: f32 = 0.5;
/// How much more of a word that both models can read the script's model has to find to replace what is in the line.
const MORE_TEXT: f32 = 1.1;
/// How much further apart a letter and a sign (`\И`) are taken to be.
const OTHER_KIND: f32 = 0.25;

impl Script {
    /// Letters that can't be Latin ones.
    fn is_own(&self, c: &ReadChar) -> bool {
        c.text.chars().any(|c| (self.has_letter)(c) && to_latin(c).is_none())
    }

    fn is_letter(&self, c: &ReadChar) -> bool {
        c.text.chars().any(self.has_letter)
    }

    /// Whether a word shows that the line has text of this script.
    fn is_sure(&self, word: &[&ReadChar]) -> bool {
        let min_score = match (word.iter().filter(|c| self.is_own(c)).count(), word.len()) {
            (0, _) => return false,
            (1, 1) if !self.has_one_letter_words => return false,
            (1, 1) => MIN_LETTER_SCORE,
            (1, _) => MIN_SHORT_WORD_SCORE,
            _ => MIN_WORD_SCORE,
        };
        word.iter().map(|c| c.score).sum::<f32>() >= min_score * word.len() as f32
    }
}

/// A script whose model is in the models folder. The model is loaded the first time a line needs it.
pub(crate) struct ScriptModel {
    script: Script,
    folder: PathBuf,
    recognizer: Option<TextRecognizer>,
    /// It could not be used, and is not tried again while the engine lives.
    pub failed: bool,
}

/// Adds the models of `models_folder` for the scripts that `models` has none of, keeping the order of the scripts. One
/// that could not be used gives way to the copy there.
pub(crate) fn add_installed(models: &mut Vec<ScriptModel>, models_folder: &Path) {
    for model in ScriptModel::installed(models_folder) {
        match models.iter_mut().find(|have| have.name() == model.name()) {
            Some(have) if have.failed => have.folder = model.folder,
            Some(_) => {}
            None => models.push(model),
        }
    }
    models.sort_by_key(|model| SCRIPTS.iter().position(|script| script.model_name == model.name()));
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Script,
    Letters,
    Other,
}

/// Neighbouring characters of one kind, as a range of the characters of a reading that are not spaces.
#[derive(Clone)]
struct Run {
    kind: Kind,
    chars: std::ops::Range<usize>,
    /// Whether it is the first one after a space.
    is_word_start: bool,
}

impl ScriptModel {
    pub fn installed(models_folder: &Path) -> Vec<Self> {
        SCRIPTS
            .into_iter()
            .filter_map(|script| {
                Some(Self { folder: crate::installed_model_folder(models_folder, script.model_name)?, script, recognizer: None, failed: false })
            })
            .collect()
    }

    pub fn name(&self) -> &'static str {
        self.script.model_name
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Gives up the loaded model, so its files are read again the next time it is asked for.
    pub fn fail(&mut self) {
        self.failed = true;
        self.recognizer = None;
    }

    pub fn recognizer(&mut self, environment: &ort::environment::Environment) -> anyhow::Result<&mut TextRecognizer> {
        if self.recognizer.is_none() {
            self.recognizer = Some(TextRecognizer::new(environment, &self.folder)?);
        }
        Ok(self.recognizer.as_mut().expect("loaded above"))
    }

    /// Puts the words of this model's script into `line` in place of what was read there, and what was left out around
    /// them. Everything else in the line stays: the main model knows Latin letters best, and a model before this one may
    /// have filled in words of its own script. The line stays as it is when it has no word of this script.
    /// Returns whether it changed.
    pub fn fill_in(&self, line: &mut Reading, mut found: Reading) -> bool {
        unmix_words(&mut found.chars);
        let old: Vec<&ReadChar> = line.chars.iter().filter(|c| !c.is_space()).collect();
        let new: Vec<&ReadChar> = found.chars.iter().filter(|c| !c.is_space()).collect();
        let pairs = pair(&old, &new);
        // What each character of `old` was read again as. One without a pair is a part of its neighbour ("bI" for "Ы").
        let read_again: Vec<Option<usize>> = old.iter().zip(&pairs).map(|(c, pair)| pair.or_else(|| nearest(&new, c))).collect();

        let mut has_script = false;
        let mut used = vec![false; new.len()];
        // Words of letters that both alphabets have ("а", "сор") go with the word before them, or the first one after.
        let mut undecided: Vec<std::ops::Range<usize>> = Vec::new();
        let mut last_choice = None;
        let runs = self.runs(&found.chars);
        for (n, Run { kind, chars: run, is_word_start }) in runs.iter().cloned().enumerate() {
            let new_score = run.clone().map(|i| new[i].score).sum::<f32>();
            // What was read in the place of the run.
            let old_run = || old.iter().zip(&read_again).filter(|(_, again)| again.is_some_and(|i| run.contains(&i)));
            let choice = match kind {
                Kind::Script if new[run.clone()].iter().any(|c| self.script.is_own(c)) => {
                    // Only the letters that Latin does not have tell the scripts apart; the others look the same to both
                    // models.
                    let own = |i: &usize| run.contains(i) && self.script.is_own(new[*i]);
                    let own_score = run.clone().filter(own).map(|i| new[i].score).sum::<f32>();
                    let old_score =
                        old.iter().zip(&pairs).filter(|(_, pair)| pair.is_some_and(|i| own(&i))).map(|(c, _)| c.score).sum::<f32>();
                    // In a word with Latin letters it takes more: "Documents" can read as "Doсиments".
                    let is_mixed = (n > 0 && !is_word_start && runs[n - 1].kind == Kind::Letters)
                        || runs.get(n + 1).is_some_and(|next| !next.is_word_start && next.kind == Kind::Letters);
                    let is_better = own_score > old_score * if is_mixed { MORE_TEXT } else { 1.0 };
                    has_script |= is_better && self.script.is_sure(&new[run.clone()]);
                    Some(is_better)
                }
                Kind::Script if old_run().next().is_none() => Some(true),
                // "ABC-123" beside Russian words.
                Kind::Script if is_in_code(&runs, n) && is_read_surely(old_run().map(|(c, _)| *c)) => continue,
                Kind::Script => last_choice,
                Kind::Letters | Kind::Other => {
                    // A line or an edge of a letter is often read as an unsure sign.
                    let min_score = if kind == Kind::Letters { crate::DEFAULT_MIN_SCORE } else { MIN_WORD_SCORE };
                    let is_better = new_score >= min_score * run.len() as f32
                        && new_score > old_run().map(|(c, _)| c.score).sum::<f32>() * MORE_TEXT;
                    used[run].fill(is_better);
                    if kind == Kind::Letters {
                        last_choice = Some(false);
                    }
                    continue;
                }
            };
            match choice {
                Some(choice) => {
                    used[run].fill(choice);
                    last_choice = Some(choice);
                    undecided.drain(..).for_each(|run| used[run].fill(choice));
                }
                None => undecided.push(run),
            }
        }
        if !has_script {
            return false;
        }

        // Each character with its place in the line and in the new reading, which differ a little.
        let mut chars: Vec<(&ReadChar, f32)> = Vec::with_capacity(old.len() + new.len());
        for (c, again) in old.iter().zip(&read_again) {
            if !again.is_some_and(|i| used[i]) {
                chars.push((c, again.map_or(c.position, |i| new[i].position)));
            }
        }
        chars.extend(new.iter().zip(&used).filter(|(_, used)| **used).map(|(c, _)| (*c, c.position)));
        chars.sort_by(|(a, _), (b, _)| a.position.total_cmp(&b.position));
        // Either reading may miss a space, so the ones of both are kept (two in one place are made one at the end).
        // But a word that is put in has none inside it.
        let in_new_word = |space: &ReadChar| {
            runs.iter().any(|Run { chars: run, .. }| {
                run.clone().all(|i| used[i]) && (new[run.start].position..new[run.end - 1].position).contains(&space.position)
            })
        };
        let mut spaces = line.chars.iter().filter(|c| c.is_space() && !in_new_word(c)).cloned().peekable();
        let mut result: Vec<ReadChar> = Vec::with_capacity(chars.len() * 2);
        for (i, &(c, place)) in chars.iter().enumerate() {
            while let Some(space) = spaces.next_if(|space| space.position < c.position) {
                result.push(space);
            }
            if let Some(&(last, last_place)) = i.checked_sub(1).map(|i| &chars[i]) {
                let spaces = found.chars.iter().filter(|c| c.is_space() && (last_place..place).contains(&c.position));
                result.extend(spaces.map(|space| ReadChar {
                    position: space.position.max(last.position).min(c.position),
                    ..space.clone()
                }));
            }
            result.push(c.clone());
        }
        result.extend(spaces);
        // Only now: which reading wins is decided by the letters as they were read.
        mend_latin_words(&mut result);
        line.chars = result;
        true
    }

    /// The runs of a reading, from left to right.
    fn runs(&self, chars: &[ReadChar]) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        let mut is_word_start = true;
        let mut i = 0;
        for c in chars {
            if c.is_space() {
                is_word_start = true;
                continue;
            }
            let kind = if self.script.is_letter(c) {
                Kind::Script
            } else if c.text.chars().any(char::is_alphanumeric) {
                Kind::Letters
            } else {
                Kind::Other
            };
            match runs.last_mut() {
                Some(last) if last.kind == kind && !is_word_start => last.chars.end = i + 1,
                _ => runs.push(Run { kind, chars: i..i + 1, is_word_start }),
            }
            is_word_start = false;
            i += 1;
        }
        runs
    }
}

/// Whether the run is a part of a word with digits or Latin letters.
fn is_in_code(runs: &[Run], n: usize) -> bool {
    let start = (0..=n).rev().find(|&i| runs[i].is_word_start).unwrap_or(0);
    let end = (n + 1..runs.len()).find(|&i| runs[i].is_word_start).unwrap_or(runs.len());
    runs[start..end].iter().any(|run| run.kind == Kind::Letters)
}

fn is_read_surely<'a>(mut chars: impl Iterator<Item = &'a ReadChar>) -> bool {
    chars.all(|c| c.score >= MIN_WORD_SCORE)
}

fn distance(a: &ReadChar, b: &ReadChar) -> f32 {
    let is_word = |c: &ReadChar| c.text.chars().any(char::is_alphanumeric);
    (a.position - b.position).abs() + if is_word(a) == is_word(b) { 0.0 } else { OTHER_KIND }
}

/// The one of `chars` closest to `c`, when it is in the same place.
fn nearest(chars: &[&ReadChar], c: &ReadChar) -> Option<usize> {
    let i = (0..chars.len()).min_by(|&a, &b| distance(chars[a], c).total_cmp(&distance(chars[b], c)))?;
    (distance(chars[i], c) <= SAME_PLACE).then_some(i)
}

/// Pairs the characters of two readings of a line that are in the same place, in order and each at most once, so that
/// the distances between them add up to the least: the character of `new` for each one of `old`.
fn pair(old: &[&ReadChar], new: &[&ReadChar]) -> Vec<Option<usize>> {
    const UNPAIRED: f32 = SAME_PLACE / 2.0;
    let columns = new.len() + 1;
    // The least distance for the characters from `i` in `old` and `j` in `new` on.
    let mut rest = vec![0.0f32; (old.len() + 1) * columns];
    for i in (0..=old.len()).rev() {
        for j in (0..=new.len()).rev() {
            rest[i * columns + j] = if i == old.len() || j == new.len() {
                (old.len() - i + new.len() - j) as f32 * UNPAIRED
            } else {
                let unpaired = rest[(i + 1) * columns + j].min(rest[i * columns + j + 1]) + UNPAIRED;
                unpaired.min(rest[(i + 1) * columns + j + 1] + distance(old[i], new[j]))
            };
        }
    }
    let mut pairs = vec![None; old.len()];
    let (mut i, mut j) = (0, 0);
    while i < old.len() && j < new.len() {
        let least = rest[i * columns + j];
        if least == rest[(i + 1) * columns + j + 1] + distance(old[i], new[j]) {
            pairs[i] = Some(j);
            (i, j) = (i + 1, j + 1);
        } else if least == rest[(i + 1) * columns + j] + UNPAIRED {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// Cyrillic letters and the Latin ones drawn the same.
const LOOKALIKES: [(char, char); 26] = [
    ('а', 'a'),
    ('е', 'e'),
    ('о', 'o'),
    ('р', 'p'),
    ('с', 'c'),
    ('у', 'y'),
    ('х', 'x'),
    ('і', 'i'),
    ('ј', 'j'),
    ('ѕ', 's'),
    ('ӏ', 'l'),
    ('А', 'A'),
    ('В', 'B'),
    ('Е', 'E'),
    ('К', 'K'),
    ('М', 'M'),
    ('Н', 'H'),
    ('О', 'O'),
    ('Р', 'P'),
    ('С', 'C'),
    ('Т', 'T'),
    ('У', 'Y'),
    ('Х', 'X'),
    ('І', 'I'),
    ('Ј', 'J'),
    ('Ӏ', 'l'),
];

/// Latin letters that the Cyrillic model writes as Cyrillic ones in a Latin word: "һ", which is drawn like "h", and the
/// ones whose italic form looks like a Latin letter ("т" like "m"). Apart from `LOOKALIKES`, which also says what letters
/// are only Cyrillic, as these still are.
const MISREAD_LATIN: [(char, char); 4] = [('һ', 'h'), ('г', 'r'), ('и', 'u'), ('т', 'm')];

fn to_latin(c: char) -> Option<char> {
    LOOKALIKES.iter().find(|(cyrillic, _)| *cyrillic == c).map(|(_, latin)| *latin)
}

fn to_cyrillic(c: char) -> Option<char> {
    LOOKALIKES.iter().find(|(_, latin)| *latin == c).map(|(cyrillic, _)| *cyrillic)
}

/// Puts each word that mixes Cyrillic with Latin lookalikes into one alphabet ("Hotkеy" with a Cyrillic "е" looks right
/// but can't be searched for or typed into a program). The letters that exist in one alphabet decide which one it is. A
/// word with such letters of both is left as it was read; one of neither is Cyrillic, as this model reads that best.
fn unmix_words(chars: &mut [ReadChar]) {
    let letter = |c: &ReadChar| c.text.chars().next().filter(|c| c.is_alphabetic());
    for word in chars.split_mut(|c| letter(c).is_none()) {
        let any = |is: &dyn Fn(char) -> bool| word.iter().filter_map(letter).any(is);
        let has_cyrillic = any(&CYRILLIC.has_letter);
        let cyrillic_only = any(&|c| (CYRILLIC.has_letter)(c) && to_latin(c).is_none());
        let latin_only = any(&|c| c.is_ascii_alphabetic() && to_cyrillic(c).is_none());
        let convert = match (cyrillic_only, latin_only) {
            (true, true) => continue,
            (false, true) => to_latin,
            _ if has_cyrillic => to_cyrillic,
            _ => continue,
        };
        for c in word {
            if let Some(converted) = letter(c).and_then(convert) {
                c.text = converted.to_string();
            }
        }
    }
}

/// Puts into Latin letters each word with Latin ones whose Cyrillic letters are all lookalikes or known misreadings
/// ("Ethеrеuт"). It takes two signs of a Latin word, as "таm" is more likely a Russian "там": letters that only Latin
/// has, or "һ", which is not a Russian letter.
fn mend_latin_words(chars: &mut [ReadChar]) {
    let letter = |c: &ReadChar| c.text.chars().next().filter(|c| c.is_alphabetic());
    let latin = |c: char| to_latin(c).or_else(|| MISREAD_LATIN.iter().find(|(cyrillic, _)| *cyrillic == c).map(|(_, latin)| *latin));
    for word in chars.split_mut(|c| letter(c).is_none()) {
        let letters = || word.iter().filter_map(letter);
        let latin_only = |c: char| c.is_ascii_alphabetic() && to_cyrillic(c).is_none();
        let signs = letters().filter(|&c| latin_only(c) || c == 'һ').count();
        if !letters().any(latin_only) || signs < 2 || letters().any(|c| (CYRILLIC.has_letter)(c) && latin(c).is_none()) {
            continue;
        }
        for c in word {
            if let Some(converted) = letter(c).and_then(latin) {
                c.text = converted.to_string();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A line with a character every half line height, or nothing where there is a `_`.
    fn line(text: &str, score: f32) -> Reading {
        let chars = text.chars().enumerate().filter(|(_, c)| *c != '_');
        Reading {
            chars: chars.map(|(i, c)| ReadChar { text: c.into(), score, position: i as f32 / 2.0 }).collect(),
            length: text.chars().count() as f32 / 2.0,
        }
    }

    /// What a line reads as with the words of a script's model in it. Both models are sure, that one a little more.
    fn filled(script: Script, main: &str, found: &str) -> String {
        filled_with(script, line(main, 0.95), line(found, 0.99))
    }

    fn filled_with(script: Script, mut main: Reading, found: Reading) -> String {
        let model = ScriptModel { script, folder: PathBuf::new(), recognizer: None, failed: false };
        if model.fill_in(&mut main, found) {
            main.join_spaces();
        }
        main.text()
    }

    #[test]
    fn mixed_words_get_one_alphabet() {
        let unmixed = |text: &str| {
            let mut reading = line(text, 1.0);
            unmix_words(&mut reading.chars);
            reading.text()
        };
        // Cyrillic "е" in Latin words, a palochka for "l", and a Latin "a" in a Russian word.
        assert_eq!(unmixed("Glamst\u{435}rdam, G\u{4c0}am Hotk\u{435}y"), "Glamsterdam, Glam Hotkey");
        assert_eq!(unmixed("з\u{61}тем нажмите Ctrl+C."), "затем нажмите Ctrl+C.");
        // Real words of either alphabet, and ones that can't be told, stay.
        assert_eq!(unmixed("Привет world, а сор IDшник"), "Привет world, а сор IDшник");
        // Neither alphabet's own letters: a Latin "H" and a Cyrillic "е".
        assert_eq!(unmixed("H\u{435}"), "Не");
    }

    #[test]
    fn latin_words_with_misread_letters_become_latin() {
        let mended = |text: &str| {
            let mut reading = line(text, 1.0);
            mend_latin_words(&mut reading.chars);
            reading.text()
        };
        // "һ" for "h", "т" for "m", "и" for "u" and "г" for "r", among lookalikes.
        assert_eq!(mended("S\u{4bb}\u{430}reX"), "ShareX");
        assert_eq!(mended("Eth\u{435}r\u{435}u\u{442}"), "Ethereum");
        assert_eq!(mended("G\u{4c0}\u{430}mst\u{435}rd\u{430}\u{442}"), "Glamsterdam");
        assert_eq!(mended("Sh\u{430}\u{433}\u{435}\u{425}, \u{415}th\u{435}\u{433}\u{435}\u{438}\u{442}"), "ShareX, Ethereum");
        assert_eq!(mended("S\u{4bb}\u{430}\u{433}\u{435}\u{425}"), "ShareX");
        // Those letters stay Cyrillic in Russian words, also beside one stray Latin letter.
        assert_eq!(mended("три пути, и итог, \u{442}\u{430}m"), "три пути, и итог, \u{442}\u{430}m");
        // A Cyrillic letter that is not one of them leaves the word mixed.
        assert_eq!(mended("IDшник USBти\u{43a}"), "IDшник USBти\u{43a}");
    }

    #[test]
    fn a_misread_latin_word_is_mended_in_the_line() {
        let filled_line = filled(CYRILLIC, "____ ________", "\u{421}еть Eth\u{435}r\u{435}u\u{442}");
        assert_eq!(filled_line, "Сеть Ethereum");
        // The main model read the word but for its last letter.
        assert_eq!(filled(CYRILLIC, "____ Ethereu_", "\u{421}еть Ether\u{435}\u{438}\u{442}"), "Сеть Ethereum");
    }

    #[test]
    fn words_of_the_script_are_put_into_the_line() {
        assert_eq!(filled(CYRILLIC, "Click _________ to open.", "Click Настройки to ореn."), "Click Настройки to open.");
        // Unsure lookalikes lose to the word they stand for.
        assert_eq!(filled(CYRILLIC, "Click Hac__o___ now", "Click Настройки now"), "Click Настройки now");
        assert_eq!(filled(CYRILLIC, "Status: \u{393}oToBO", "Status: Готово"), "Status: Готово");
        // One letter that Latin does not have is enough in a word.
        assert_eq!(filled(CYRILLIC, "__ / HeT", "Да / Нет"), "Да / Нет");
        // A word of letters that both alphabets have goes with the one before it.
        assert_eq!(filled(CYRILLIC, "______ a ___ a", "Привет а как а"), "Привет а как а");
        // Words the main model left out beside them, and a longer reading of one it cut off.
        assert_eq!(filled(CYRILLIC, "____: ______ ab__", "Файл: config abcd"), "Файл: config abcd");
        // Text of a script this model does not know is not lost.
        assert_eq!(filled(CYRILLIC, "\u{6587}\u{5b57} ______", "__ Привет"), "\u{6587}\u{5b57} Привет");
    }

    #[test]
    fn words_beside_the_ones_of_the_script_stay() {
        // Joined to it, or garbled by the script's model.
        assert_eq!(filled(CYRILLIC, r"C:\____\Docs", r"C:\Иван\Dосs"), r"C:\Иван\Docs");
        assert_eq!(filled(CYRILLIC, "____ Documents", "Файл Doсиments"), "Файл Documents");
        // Codes of letters that both alphabets have.
        assert_eq!(filled(CYRILLIC, "Status: ______; ABC-123", "Status: Готово; АВС-123"), "Status: Готово; ABC-123");
        assert_eq!(filled(CYRILLIC, "AB123 / ______", "АВ123 / готово"), "AB123 / готово");
        assert_eq!(filled(CYRILLIC, "HE ________", "НЕ нажимать"), "НЕ нажимать");
        assert_eq!(filled(KOREAN, "ShareX__ OCR", "5hareX에서 0CR"), "ShareX에서 OCR");
        // A word of an earlier model's script, which this one spells in Latin letters.
        assert_eq!(filled(KOREAN, "Привет _____!", "IpMBeT 안녕하세요!"), "Привет 안녕하세요!");
        // The space that only one of the models saw, and none inside a word.
        assert_eq!(filled(KOREAN, "Ready: __", "Ready:_완료"), "Ready: 완료");
        assert_eq!(filled(KOREAN, "OK __ __", "OK 안녕_하세"), "OK 안녕하세");
        // A sign that the models place a little apart keeps the space on its side.
        let mut found = line("Тема: да", 0.99);
        found.chars.iter_mut().for_each(|c| c.position -= 0.3);
        assert_eq!(filled_with(CYRILLIC, line("Te__: __", 0.8), found), "Тема: да");
    }

    #[test]
    fn places_can_differ_a_little() {
        for shift in [-0.3, -0.2, 0.2, 0.3] {
            let mut found = line("Open Настройки now.", 0.99);
            found.chars.iter_mut().for_each(|c| c.position += shift);
            assert_eq!(filled_with(CYRILLIC, line("Open _________ now.", 0.8), found), "Open Настройки now.", "{shift}");
        }
    }

    #[test]
    fn a_line_without_words_of_the_script_stays() {
        assert_eq!(filled(CYRILLIC, "a file ______ CO", "а file ______ СО"), "a file  CO");
        assert_eq!(filled(CYRILLIC, "__ File", "Ж_ File"), " File", "an icon");
        assert_eq!(filled(KOREAN, "__ File", "ㅁ_ File"), " File", "an icon");
        let unsure = filled_with(CYRILLIC, line("___ File", 0.99), line("Жйц File", 0.6));
        assert_eq!(unsure, " File", "a guess");
        let surer = filled_with(CYRILLIC, line("kernel", 0.99), line("кегпеl", 0.9));
        assert_eq!(surer, "kernel", "the main model is surer");
    }
}
