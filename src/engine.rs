//! Recognition thread: owns the loaded model, runs one tinyasr session per recording.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::Instant;

use tinyasr::{Event, Models, Options, Session, Word};

const THREADS: usize = 4;
const BEAM: usize = 4;

/// The language choice that lets the recognizer pick among all of the model's languages.
pub const AUTO: &str = "auto";

pub enum Cmd {
    /// Load a model (.tzf); `choice`: the language set in the menu, `system`: the user's language (BCP 47, e.g.
    /// "ru-RU"), see `pick_langs`.
    Load { model: PathBuf, choice: String, system: String },
    /// `by_sentence`: each sentence goes out as soon as it is final (`Out::Sentence`).
    Start { id: u64, by_sentence: bool },
    Audio(Vec<f32>),
    Stop,
    Cancel,
}

pub enum Out {
    /// A model is ready; `langs`: the codes of its languages.
    Loaded { langs: Vec<String> },
    /// Live text: `stable` (full-context decode), `tail` (newest streaming guess).
    Live { id: u64, stable: String, tail: String },
    /// By sentence: the next final piece of the text, with the space that separates it from the one before.
    Sentence { id: u64, text: String },
    /// The text; by sentence, what is left of it. Also when a recording could not run (no model loaded): the main
    /// thread then just closes it.
    Final { id: u64, text: String },
    /// A model file that does not load (e.g. a broken download).
    Failed { model: PathBuf, error: String },
}

pub fn start(vad: PathBuf, out: impl Fn(Out) + Send + 'static) -> Sender<Cmd> {
    let vad = std::fs::read(&vad).unwrap_or_else(|e| panic!("{}: {e}", vad.display()));
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("asr".into())
        .spawn(move || {
            unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) };
            run(&vad, &rx, &out);
        })
        .expect("spawn asr thread");
    tx
}

/// `choice` is one of the model's languages: only that one; `AUTO`: all of them, the recognizer picking per sentence.
/// Anything else (nothing chosen, or a language of another model) goes by the system language.
/// The model knows the system language: only that one. Its English speech still comes out in English, while a
/// language guess costs a full pass per language and confuses neighbours (en-ru-uk: Russian heard as Ukrainian).
/// Otherwise all of the model's languages, the recognizer picking per sentence.
fn pick_langs(langs: &[String], choice: &str, system: &str) -> Vec<String> {
    let base = |c: &str| c.split(['-', '_']).next().unwrap_or(c).to_ascii_lowercase();
    if choice == AUTO {
        return langs.to_vec();
    }
    let chosen = langs.iter().find(|l| *l == choice);
    match chosen.or_else(|| langs.iter().find(|l| base(l) == base(system))) {
        Some(l) => vec![l.clone()],
        None => langs.to_vec(),
    }
}

fn load(model: &PathBuf, vad: &[u8], choice: &str, system: &str) -> Result<(Models, Vec<String>), String> {
    let t = Instant::now();
    let asr = Mapped::open(model)?;
    let mut m = Models::load(tinyasr::Files { asr: asr.bytes(), vad })?;
    drop(asr);
    m.set_threads(THREADS);
    let all: Vec<String> = m.langs().into_iter().map(String::from).collect();
    let langs = pick_langs(&all, choice, system);
    // Warm-up: starts the worker threads and fills the buffer pool before the first real recording.
    let mut s = new_session(&m, &langs);
    s.push(&vec![0.0; 16_000]);
    s.finish();
    drop(s);
    eprintln!("nevis: {} ({}) ready in {:?}", model.display(), langs.join(","), t.elapsed());
    Ok((m, langs))
}

/// A model file mapped read-only: `Models::load` copies what it keeps, so the 30-40 MB of the file never sit on the
/// heap (read into it, they stayed in the process after the free: malloc keeps blocks that size). A download replaces
/// the file by rename, which leaves a mapping of the old one intact.
struct Mapped {
    p: *mut libc::c_void,
    len: usize,
}

impl Mapped {
    fn open(path: &PathBuf) -> Result<Mapped, String> {
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let len = f.metadata().map_err(|e| e.to_string())?.len() as usize;
        if len == 0 {
            return Err("empty model file".into());
        }
        let p = unsafe { libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, f.as_raw_fd(), 0) };
        if p == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(Mapped { p, len })
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.p.cast(), self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        unsafe { libc::munmap(self.p, self.len) };
    }
}

fn new_session<'m>(m: &'m Models, langs: &[String]) -> Session<'m> {
    let t0 = Instant::now();
    let codes: Vec<&str> = langs.iter().map(String::as_str).collect();
    Session::new(
        m,
        &codes,
        Options {
            start_lang: langs[0].clone(),
            clock: Some(Box::new(move || t0.elapsed().as_secs_f64())),
            beam: BEAM,
            ..Default::default()
        },
    )
}

fn run(vad: &[u8], rx: &Receiver<Cmd>, out: &impl Fn(Out)) {
    let mut loaded: Option<(Models, Vec<String>)> = None;
    let mut next: Option<Cmd> = None;
    loop {
        let cmd = match next.take() {
            Some(c) => c,
            None => match rx.recv() {
                Ok(c) => c,
                Err(_) => return,
            },
        };
        match cmd {
            Cmd::Load { model, choice, system } => {
                drop(loaded.take()); // free the old model first
                match load(&model, vad, &choice, &system) {
                    Ok((m, langs)) => {
                        out(Out::Loaded { langs: m.langs().into_iter().map(String::from).collect() });
                        loaded = Some((m, langs));
                    }
                    Err(error) => out(Out::Failed { model, error }),
                }
            }
            Cmd::Start { id, by_sentence } => match &loaded {
                Some((m, langs)) => next = record(m, langs, id, by_sentence, rx, out),
                None => out(Out::Final { id, text: String::new() }),
            },
            Cmd::Audio(_) | Cmd::Stop | Cmd::Cancel => {}
        }
    }
}

/// One recording. Returns a command that ended it early (the main thread cancels before sending those).
fn record(
    models: &Models,
    langs: &[String],
    id: u64,
    by_sentence: bool,
    rx: &Receiver<Cmd>,
    out: &impl Fn(Out),
) -> Option<Cmd> {
    let mut s = new_session(models, langs);
    let mut text = Transcript::default();
    let mut pending: Option<Cmd> = None;
    loop {
        let cmd = match pending.take() {
            Some(c) => c,
            None => rx.recv().ok()?,
        };
        match cmd {
            Cmd::Audio(mut x) => {
                // Push everything queued at once: one call, one UI update.
                loop {
                    match rx.try_recv() {
                        Ok(Cmd::Audio(y)) => x.extend_from_slice(&y),
                        Ok(c) => {
                            pending = Some(c);
                            break;
                        }
                        Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
                    }
                }
                if text.apply(s.push(&x)) {
                    out(Out::Live { id, stable: text.stable(), tail: text.tail.clone() });
                }
                if by_sentence && let Some(text) = text.take_sentence() {
                    out(Out::Sentence { id, text });
                }
            }
            Cmd::Stop => {
                let t = Instant::now();
                text.apply(s.finish());
                eprintln!("nevis: finish {:?}", t.elapsed());
                out(Out::Final { id, text: text.rest() });
                return None;
            }
            Cmd::Cancel => return None,
            c @ (Cmd::Start { .. } | Cmd::Load { .. }) => return Some(c),
        }
    }
}

#[derive(Default)]
struct Transcript {
    committed: String,
    /// How much of `committed` went out already (bytes).
    sent: usize,
    open: String,
    tail: String,
}

impl Transcript {
    /// Applies events; true if the visible text changed.
    fn apply(&mut self, events: Vec<Event>) -> bool {
        let mut changed = false;
        for e in events {
            match e {
                Event::Commit(w) => {
                    append(&mut self.committed, &w);
                    self.open.clear();
                    self.tail.clear();
                    changed = true;
                }
                Event::Partial { open, tail } => {
                    self.open = join(&open);
                    self.tail = join(&tail);
                    changed = true;
                }
                Event::Language(_) | Event::Eou { .. } => {}
            }
        }
        changed
    }

    fn stable(&self) -> String {
        glue(&self.committed, &self.open)
    }

    /// What was committed since the last call. Committed words never change, so it can go out while the user speaks.
    fn take_sentence(&mut self) -> Option<String> {
        let new = self.committed[self.sent..].to_string();
        self.sent = self.committed.len();
        (!new.is_empty()).then_some(new)
    }

    /// The final text after what `take_sentence` gave out.
    fn rest(&self) -> String {
        self.final_text().get(self.sent..).unwrap_or_default().to_string()
    }

    fn final_text(&self) -> String {
        let t = glue(&glue(&self.committed, &self.open), &self.tail);
        // At finish an unfinished sentence ends in "..." (cut off mid-thought): dictation leaves it bare.
        let t = t.trim();
        t.strip_suffix("...").unwrap_or(t).trim_end().to_string()
    }
}

fn join(words: &[Word]) -> String {
    let mut s = String::new();
    append(&mut s, words);
    s
}

fn append(s: &mut String, words: &[Word]) {
    for w in words {
        if !s.is_empty() && !w.join {
            s.push(' ');
        }
        s.push_str(&w.text);
    }
}

fn glue(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (_, true) => a.to_string(),
        (true, false) => b.to_string(),
        (false, false) => format!("{a} {b}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{AUTO, Event, Transcript, Word, pick_langs};

    fn pick(choice: &str, system: &str) -> Vec<String> {
        pick_langs(&["en".to_string(), "fa".to_string()], choice, system)
    }

    #[test]
    fn default_follows_the_system_language() {
        assert_eq!(pick("", "fa-IR"), ["fa"]);
        assert_eq!(pick("", "de-DE"), ["en", "fa"]);
    }

    #[test]
    fn a_choice_overrides_the_system_language() {
        assert_eq!(pick("fa", "en-US"), ["fa"]);
        assert_eq!(pick(AUTO, "en-US"), ["en", "fa"]);
    }

    #[test]
    fn a_language_of_another_model_is_ignored() {
        assert_eq!(pick("ru", "en-US"), ["en"]);
    }

    fn commit(text: &str) -> Event {
        let word = |w: &str| Word { text: w.into(), start: 0.0, end: 0.0, join: false };
        Event::Commit(text.split(' ').map(word).collect())
    }

    #[test]
    fn sentences_add_up_to_the_whole_text() {
        let mut t = Transcript::default();
        assert_eq!(t.take_sentence(), None);
        t.apply(vec![commit("سلام، خوبی؟")]);
        assert_eq!(t.take_sentence().as_deref(), Some("سلام، خوبی؟"));
        assert_eq!(t.take_sentence(), None);
        t.apply(vec![commit("I am fine.")]);
        assert_eq!(t.take_sentence().as_deref(), Some(" I am fine."));
        t.apply(vec![commit("And you...")]);
        assert_eq!(t.rest(), " And you");
    }

    #[test]
    fn nothing_is_left_after_the_last_sentence() {
        let mut t = Transcript::default();
        t.apply(vec![commit("Well...")]);
        assert_eq!(t.take_sentence().as_deref(), Some("Well..."));
        assert_eq!(t.rest(), "");
    }

    #[test]
    fn without_sentences_the_rest_is_everything() {
        let mut t = Transcript::default();
        t.apply(vec![commit("One."), commit("Two.")]);
        assert_eq!(t.rest(), "One. Two.");
    }
}
