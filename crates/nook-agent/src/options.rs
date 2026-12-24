//! The options with a value in the arguments of an agent.

/// An option that has a value.
pub(crate) struct WithValue {
    /// Its value can follow it in the same word, as in `-cvalue`.
    pub(crate) short: Option<&'static str>,
    pub(crate) long: &'static str,
}

/// Takes `option` out of `args`, and returns its values. What comes after `--` is no option.
pub(crate) fn take(args: &mut Vec<String>, option: &WithValue) -> Result<Vec<String>, String> {
    let (mut values, mut others) = (Vec::new(), Vec::new());
    let mut rest = std::mem::take(args).into_iter();
    while let Some(arg) = rest.next() {
        if arg == option.long || Some(arg.as_str()) == option.short {
            let value = rest.next();
            values.push(value.ok_or_else(|| format!("{arg} in its args has no value"))?);
        } else if let Some(value) = joined(&arg, option) {
            values.push(value.to_owned());
        } else {
            let is_end = arg == "--";
            others.push(arg);
            if is_end {
                others.extend(rest.by_ref());
            }
        }
    }
    *args = others;
    Ok(values)
}

/// The value in `arg`, if it is `option` with its value in one word.
fn joined<'a>(arg: &'a str, option: &WithValue) -> Option<&'a str> {
    let long = arg.strip_prefix(option.long);
    long.and_then(|rest| rest.strip_prefix('=')).or_else(|| {
        let rest = arg.strip_prefix(option.short?)?;
        Some(rest.strip_prefix('=').unwrap_or(rest))
    })
}

#[cfg(test)]
mod tests {
    use super::{WithValue, take};

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|&arg| arg.to_owned()).collect()
    }

    #[test]
    fn an_option_is_found_in_every_form_but_not_after_the_end_of_the_options() {
        let all = [
            "exec",
            "-c",
            "a=1",
            "-cb=2",
            "-c=c=3",
            "--config",
            "d=4",
            "--config=e=5",
            "--color",
            "--",
            "-c",
            "f=6",
        ];
        for (short, values, others) in [
            (
                Some("-c"),
                &["a=1", "b=2", "c=3", "d=4", "e=5"][..],
                &["exec", "--color", "--", "-c", "f=6"][..],
            ),
            (
                None,
                &["d=4", "e=5"],
                &[
                    "exec", "-c", "a=1", "-cb=2", "-c=c=3", "--color", "--", "-c", "f=6",
                ],
            ),
        ] {
            let long = "--config";
            let mut args = owned(&all);
            let taken = take(&mut args, &WithValue { short, long });
            assert_eq!(taken, Ok(owned(values)));
            assert_eq!(args, others);
        }
    }

    #[test]
    fn an_option_without_its_value_is_an_error() {
        let option = WithValue {
            short: Some("-s"),
            long: "--sandbox",
        };
        for name in ["-s", "--sandbox"] {
            let error = format!("{name} in its args has no value");
            assert_eq!(take(&mut owned(&["exec", name]), &option), Err(error));
        }
    }
}
