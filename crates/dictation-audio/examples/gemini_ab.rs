//! Developer only: compare both Gemini live transcription models on one fixture.
//!
//! Dry run by default: validates the fixture and prints the plan, with no
//! network. `--live` streams the fixture at real pace through the production
//! `realtime::Session` and needs `GEMINI_API_KEY` in the environment.
//!
//! ```sh
//! cargo run -p graffitty-dictation-audio --example gemini_ab -- --fixture <raw.pcm> [--pairs 3] [--language auto] [--live]
//! cargo test -p graffitty-dictation-audio --example gemini_ab
//! ```
//!
//! - Fixture: raw mono 16 kHz signed PCM16, little-endian, 0.1 s to 600 s.
//!   It is upsampled ×3 (sample hold) to the Session's 48 kHz; the Session's
//!   own low-pass decimator brings it back to 16 kHz.
//! - Each pair runs both models, alternating which goes first.
//! - Output: per run, the model, outcome and timings; then counts by model.
//!   Only `ok` (done, no error, non-empty text) is a successful transcript.
//!   Errors, the key, transcripts, paths and audio are never printed.
use graffitty_dictation_audio::{
    RATE, client_provider as cp,
    live::MAX_INPUT_SAMPLES,
    realtime::{Session, TransportFailure},
};
use std::time::{Duration, Instant};

const FIXTURE_RATE: usize = 16_000;
const UPSAMPLE: usize = RATE / FIXTURE_RATE;
const CHUNK: usize = MAX_INPUT_SAMPLES / UPSAMPLE; // 100 ms of fixture samples.
const MAX_SECONDS: usize = 600;
const MAX_PAIRS: usize = 20;
/// After the audio: connection, setup and final waits (12 s each) and margin.
const WAIT_AFTER_AUDIO: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);

#[derive(Debug, PartialEq)]
struct Args {
    fixture: String,
    pairs: usize,
    language: String,
    live: bool,
}

fn parse(mut argv: impl Iterator<Item = String>) -> Result<Args, &'static str> {
    let mut args = Args {
        fixture: String::new(),
        pairs: 3,
        language: "auto".into(),
        live: false,
    };
    while let Some(flag) = argv.next() {
        match flag.as_str() {
            "--live" => args.live = true,
            "--fixture" => args.fixture = argv.next().ok_or("--fixture needs a file")?,
            "--pairs" => {
                args.pairs = argv
                    .next()
                    .and_then(|n| n.parse().ok())
                    .filter(|n| (1..=MAX_PAIRS).contains(n))
                    .ok_or("--pairs must be 1 to 20")?
            }
            "--language" => {
                args.language = argv
                    .next()
                    .filter(|l| valid_language(l))
                    .ok_or("--language must be auto or a code like en-US")?
            }
            _ => return Err("unknown argument; see the example's docs"),
        }
    }
    if args.fixture.is_empty() {
        return Err("--fixture is required");
    }
    Ok(args)
}

fn valid_language(language: &str) -> bool {
    (1..=16).contains(&language.len())
        && language
            .bytes()
            .all(|b| b.is_ascii_alphabetic() || b == b'-')
}

/// The fixture's length in seconds, or why it is refused.
fn validate(pcm: &[u8]) -> Result<f64, &'static str> {
    let samples = pcm.len() / 2;
    if !pcm.len().is_multiple_of(2) {
        return Err("fixture: odd byte count, not PCM16");
    }
    if samples < CHUNK {
        return Err("fixture: shorter than 0.1 s");
    }
    if samples > MAX_SECONDS * FIXTURE_RATE {
        return Err("fixture: longer than 600 s");
    }
    Ok(samples as f64 / FIXTURE_RATE as f64)
}

/// The models in pair `index`'s order: the first model leads every even pair.
fn order<'a>(models: &[&'a str; 2], index: usize) -> [&'a str; 2] {
    if index.is_multiple_of(2) {
        *models
    } else {
        [models[1], models[0]]
    }
}

/// 16 kHz PCM16 bytes to the Session's 48 kHz by holding each sample.
fn upsample(chunk: &[u8]) -> Vec<u8> {
    chunk
        .chunks_exact(2)
        .flat_map(|s| std::iter::repeat_n([s[0], s[1]], UPSAMPLE).flatten())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Outcome {
    Ok,
    Empty,
    Auth,
    Refused,
    Quota,
    Failed,
    Disconnected,
    Expired,
    Timeout,
}

impl Outcome {
    const ALL: [Outcome; 9] = [
        Self::Ok,
        Self::Empty,
        Self::Auth,
        Self::Refused,
        Self::Quota,
        Self::Failed,
        Self::Disconnected,
        Self::Expired,
        Self::Timeout,
    ];

    fn name(self) -> &'static str {
        [
            "ok",
            "empty",
            "auth",
            "refused",
            "quota",
            "failed",
            "disconnected",
            "expired",
            "timeout",
        ][self as usize]
    }
}

/// Only a finished, error-free run with text is `Ok`. A rejected append
/// cancels the worker, which then ends without an error: that is `Failed`.
fn classify(done: bool, error: Option<&str>, has_text: bool, rejected: bool) -> Outcome {
    match error {
        Some(cp::BAD_KEY) => Outcome::Auth,
        Some(cp::MODEL) => Outcome::Refused,
        Some(cp::QUOTA) => Outcome::Quota,
        Some(_) => Outcome::Failed,
        None if !done => Outcome::Timeout,
        None if rejected => Outcome::Failed,
        None if has_text => Outcome::Ok,
        None => Outcome::Empty,
    }
}

#[derive(Debug, PartialEq)]
struct Run {
    model: &'static str,
    outcome: Outcome,
    /// From the start to the first text, and from Finish to done.
    first_text_ms: Option<u128>,
    final_ms: Option<u128>,
    total_ms: u128,
}

fn line(pair: usize, run: &Run) -> String {
    let ms = |v: Option<u128>| v.map_or("-".into(), |v| v.to_string());
    format!(
        "pair {pair} {} {} first_text_ms {} final_ms {} total_ms {}",
        run.model,
        run.outcome.name(),
        ms(run.first_text_ms),
        ms(run.final_ms),
        run.total_ms
    )
}

/// Counts by model and outcome, and the median final latency of `ok` runs.
fn summary(models: &[&str; 2], runs: &[Run]) -> Vec<String> {
    models
        .iter()
        .map(|model| {
            let mine: Vec<_> = runs.iter().filter(|r| r.model == *model).collect();
            let counts = Outcome::ALL
                .iter()
                .map(|o| {
                    format!(
                        "{} {}",
                        o.name(),
                        mine.iter().filter(|r| r.outcome == *o).count()
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            let mut ok: Vec<u128> = mine
                .iter()
                .filter(|r| r.outcome == Outcome::Ok)
                .filter_map(|r| r.final_ms)
                .collect();
            ok.sort_unstable();
            let median = match ok.len() {
                0 => "-".into(),
                n => ((ok[(n - 1) / 2] + ok[n / 2]) / 2).to_string(),
            };
            format!(
                "{model} runs {} {counts} median_ok_final_ms {median}",
                mine.len()
            )
        })
        .collect()
}

/// One real-pace run. Nothing it returns holds text, errors or audio.
fn run(model: &'static str, key: &str, language: &str, pcm: &[u8]) -> Run {
    let started = Instant::now();
    let elapsed = |at: Instant| at.elapsed().as_millis();
    let mut session = match Session::new("gemini", model, key, language) {
        Ok(session) => session,
        Err(error) => {
            let outcome = classify(true, Some(error.as_str()), false, true);
            return Run {
                model,
                outcome,
                first_text_ms: None,
                final_ms: None,
                total_ms: elapsed(started),
            };
        }
    };
    let (mut rejected, mut first_text_ms) = (false, None);
    let mut note = |text: &str| {
        if first_text_ms.is_none() && !text.is_empty() {
            first_text_ms = Some(elapsed(started));
        }
    };
    for (index, chunk) in pcm.chunks(CHUNK * 2).enumerate() {
        let due = started + Duration::from_millis(100 * index as u64);
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        let snapshot = session.snapshot();
        note(&snapshot.text);
        // The worker can end mid-hold. The sender deliberately accepts
        // queued bytes after disconnect while the worker publishes its error.
        if snapshot.done || session.append_pcm16(&upsample(chunk)).is_err() {
            rejected = true;
            break;
        }
    }
    rejected |= session.finish().is_err();
    let finished = Instant::now();
    let deadline = finished + WAIT_AFTER_AUDIO;
    let snapshot = loop {
        let snapshot = session.snapshot();
        note(&snapshot.text);
        if snapshot.done || Instant::now() >= deadline {
            break snapshot;
        }
        std::thread::sleep(POLL);
    };
    let outcome = match snapshot.transport_failure {
        Some(TransportFailure::Disconnected) => Outcome::Disconnected,
        Some(TransportFailure::Expired) => Outcome::Expired,
        Some(TransportFailure::Timeout) => Outcome::Timeout,
        None => classify(
            snapshot.done,
            snapshot.error.as_deref(),
            !snapshot.text.is_empty(),
            rejected,
        ),
    };
    let final_ms = (snapshot.done && !rejected).then(|| elapsed(finished));
    // Dropping the session cancels a run that timed out.
    Run {
        model,
        outcome,
        first_text_ms,
        final_ms,
        total_ms: elapsed(started),
    }
}

/// Exit with a fixed message: never an error, path, key or transcript.
fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2)
}

fn main() {
    let args = parse(std::env::args().skip(1)).unwrap_or_else(|e| fail(e));
    let pcm = std::fs::read(&args.fixture).unwrap_or_else(|_| fail("fixture: unreadable"));
    let seconds = validate(&pcm).unwrap_or_else(|e| fail(e));
    let models: [&'static str; 2] = cp::models("gemini")
        .try_into()
        .unwrap_or_else(|_| fail("expected two Gemini models"));
    println!(
        "fixture {seconds:.1} s, {} pairs, language {}",
        args.pairs, args.language
    );
    if !args.live {
        for pair in 0..args.pairs {
            println!(
                "pair {} order {} then {}",
                pair + 1,
                order(&models, pair)[0],
                order(&models, pair)[1]
            );
        }
        println!("dry run: add --live with GEMINI_API_KEY set to stream");
        return;
    }
    let key = std::env::var("GEMINI_API_KEY")
        .ok()
        .filter(|k| !k.trim().is_empty())
        .unwrap_or_else(|| fail("--live needs GEMINI_API_KEY in the environment"));
    let mut runs = Vec::new();
    for pair in 0..args.pairs {
        for model in order(&models, pair) {
            let result = run(model, &key, &args.language, &pcm);
            println!("{}", line(pair + 1, &result));
            runs.push(result);
        }
    }
    for row in summary(&models, &runs) {
        println!("{row}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, &'static str> {
        parse(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn a_dry_run_is_the_default_and_bad_arguments_are_refused() {
        let parsed = args(&["--fixture", "f.pcm"]).unwrap();
        assert_eq!(
            parsed,
            Args {
                fixture: "f.pcm".into(),
                pairs: 3,
                language: "auto".into(),
                live: false
            }
        );
        assert!(
            args(&[
                "--fixture",
                "f",
                "--live",
                "--pairs",
                "20",
                "--language",
                "en-US"
            ])
            .unwrap()
            .live
        );
        let refused: [&[&str]; 8] = [
            &[],
            &["--live"],
            &["--fixture"],
            &["--fixture", "f", "--pairs", "0"],
            &["--fixture", "f", "--pairs", "21"],
            &["--fixture", "f", "--pairs", "x"],
            &["--fixture", "f", "--language", "en;rm"],
            &["--fixture", "f", "--key", "k"],
        ];
        for bad in refused {
            assert!(args(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn the_fixture_must_be_whole_pcm16_from_a_tenth_of_a_second_to_ten_minutes() {
        assert_eq!(validate(&vec![0; CHUNK * 2]), Ok(0.1));
        assert_eq!(validate(&vec![0; FIXTURE_RATE * 2 * 3]), Ok(3.0));
        assert!(validate(&[]).is_err());
        assert!(validate(&vec![0; CHUNK * 2 - 2]).is_err());
        assert!(validate(&vec![0; CHUNK * 2 + 1]).is_err());
        assert!(validate(&vec![0; (MAX_SECONDS * FIXTURE_RATE + 1) * 2]).is_err());
        assert_eq!(
            CHUNK * UPSAMPLE,
            MAX_INPUT_SAMPLES,
            "each 100 ms chunk fits one Session append"
        );
    }

    #[test]
    fn every_pair_runs_both_models_and_alternates_which_leads() {
        let models = ["a", "b"];
        let orders: Vec<_> = (0..4).map(|i| order(&models, i)).collect();
        assert_eq!(orders, [["a", "b"], ["b", "a"], ["a", "b"], ["b", "a"]]);
        assert_eq!(
            cp::models("gemini").len(),
            2,
            "both supported models are compared"
        );
    }

    #[test]
    fn upsampling_holds_each_sample_for_the_session_rate() {
        assert_eq!(
            upsample(&[1, 2, 3, 4]),
            [1, 2, 1, 2, 1, 2, 3, 4, 3, 4, 3, 4]
        );
        assert_eq!(upsample(&vec![7; CHUNK * 2]).len(), MAX_INPUT_SAMPLES * 2);
    }

    #[test]
    fn only_a_finished_error_free_run_with_text_succeeds() {
        assert_eq!(classify(true, None, true, false), Outcome::Ok);
        assert_eq!(classify(true, None, false, false), Outcome::Empty);
        assert_eq!(
            classify(true, Some(cp::BAD_KEY), true, false),
            Outcome::Auth
        );
        assert_eq!(
            classify(true, Some(cp::MODEL), true, false),
            Outcome::Refused
        );
        assert_eq!(classify(true, Some(cp::QUOTA), true, false), Outcome::Quota);
        // Unclassified errors still fail even when preview text survives.
        assert_eq!(
            classify(true, Some(cp::FAILED), true, false),
            Outcome::Failed
        );
        assert_eq!(classify(false, None, true, false), Outcome::Timeout);
        assert_eq!(
            classify(true, None, true, true),
            Outcome::Failed,
            "a rejected append cancels the run"
        );
    }

    #[test]
    fn the_report_counts_by_model_and_holds_only_names_and_numbers() {
        let run = |model, outcome, final_ms| Run {
            model,
            outcome,
            first_text_ms: Some(400),
            final_ms,
            total_ms: 5000,
        };
        let runs = [
            run("a", Outcome::Ok, Some(300)),
            run("b", Outcome::Failed, Some(10)),
            run("a", Outcome::Ok, Some(500)),
            run("b", Outcome::Timeout, None),
            run("a", Outcome::Empty, Some(100)),
        ];
        assert_eq!(
            line(2, &runs[3]),
            "pair 2 b timeout first_text_ms 400 final_ms - total_ms 5000"
        );
        let rows = summary(&["a", "b"], &runs);
        assert_eq!(
            rows[0],
            "a runs 3 ok 2 empty 1 auth 0 refused 0 quota 0 failed 0 disconnected 0 expired 0 timeout 0 median_ok_final_ms 400"
        );
        assert_eq!(
            rows[1],
            "b runs 2 ok 0 empty 0 auth 0 refused 0 quota 0 failed 1 disconnected 0 expired 0 timeout 1 median_ok_final_ms -"
        );
    }
}
