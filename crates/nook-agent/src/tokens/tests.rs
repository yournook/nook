use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use jiff::Timestamp;
use serde_json::json;

use super::{Amount, ReadLimit, Tokens, Used};

/// More than any test reads.
pub(crate) const WIDE: ReadLimit = ReadLimit {
    bytes: u64::MAX,
    time: Duration::from_hours(1),
};

/// An empty directory that is deleted at the end.
pub(crate) struct Dir(PathBuf);

impl Dir {
    pub(crate) fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("nook-{name}-{}-{number}", std::process::id());
        let dir = std::env::temp_dir().join(name);
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// The directories above it are made too.
    pub(crate) fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn time(text: &str) -> SystemTime {
    text.parse::<Timestamp>().unwrap().into()
}

/// The numbers in the order of the fields, without the cost. A `-` is unknown, and `+` stands
/// behind one that is not exact. A `c` behind the input says that it can have the cache in it.
pub(crate) fn shown(tokens: &Tokens) -> String {
    let Tokens {
        total,
        input,
        input_has_cache,
        cache_read,
        cache_written,
        output,
        reasoning,
        cost_micro_usd: _,
    } = tokens;
    let all = [total, input, cache_read, cache_written, output, reasoning];
    let mut all = all.map(|amount| match amount.count() {
        None => "-".to_owned(),
        Some(count) if amount.is_exact() => count.to_string(),
        Some(count) => format!("{count}+"),
    });
    if *input_has_cache {
        all[1].push('c');
    }
    all.join(" ")
}

/// #607: "a number that an agent does not give is unknown and never 0, also in a sum".
#[test]
fn a_sum_with_an_unknown_part_is_at_least_the_rest() {
    let [five, more, zero] = [5, 7, 0].map(Amount::exactly);
    let unknown = Amount::UNKNOWN;
    assert_eq!(five + more, Amount::exactly(12));
    assert_eq!(five + unknown, Amount::at_least(5));
    assert_eq!(five + Amount::at_least(7), Amount::at_least(12));
    assert_eq!(unknown + unknown, unknown);
    assert_eq!(zero + unknown, unknown);
    assert_eq!(unknown.count(), None);
    assert_eq!(zero.count(), Some(0));
    assert_eq!(Amount::at_least(0), unknown);
    let huge = Amount::exactly(u64::MAX);
    assert_eq!(huge + five, huge);

    let of_run = Tokens {
        total: five,
        ..Tokens::UNKNOWN
    };
    let sum: Tokens = [of_run, Tokens::UNKNOWN].into_iter().sum();
    assert_eq!(shown(&sum), "5+ - - - - -");
    assert_eq!([].into_iter().sum::<Tokens>(), Tokens::NONE);

    let with_cache = Tokens {
        input: five,
        input_has_cache: true,
        ..Tokens::NONE
    };
    let sums = [with_cache + of_run, of_run + with_cache, of_run + of_run];
    assert_eq!(sums.map(|sum| sum.input_has_cache), [true, true, false]);
}

#[test]
fn an_unknown_number_is_null_and_a_missing_one_is_unknown() {
    let tokens = Tokens {
        total: Amount::at_least(5),
        input: Amount::exactly(0),
        ..Tokens::UNKNOWN
    };
    let json = json!({
        "total": { "count": 5, "is_exact": false },
        "input": { "count": 0, "is_exact": true },
        "input_has_cache": false,
        "cache_read": null,
        "cache_written": null,
        "output": null,
        "reasoning": null,
        "cost_micro_usd": null,
    });
    assert_eq!(serde_json::to_value(tokens).unwrap(), json);
    assert_eq!(serde_json::from_value::<Tokens>(json).unwrap(), tokens);
    let short = json!({
        "total": { "count": 5, "is_exact": false },
        "input": { "count": 0, "is_exact": true },
    });
    assert_eq!(serde_json::from_value::<Tokens>(short).unwrap(), tokens);
}

#[test]
fn a_cost_is_rounded_once_and_always_fits() {
    let cost = |cost| {
        let used = Used {
            cost,
            ..Used::default()
        };
        used.cost(true).count()
    };
    assert_eq!(cost(0.1 + 0.2), Some(300_000));
    assert_eq!(cost(1e300), Some(u64::MAX));
    assert_eq!(cost(f64::NAN), Some(0));
}
