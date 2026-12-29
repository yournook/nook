//! The options with a value in the arguments of an agent.

/// An option that has a value.
pub(crate) struct WithValue {
    /// Its value can follow it in the same word, as in `-cvalue`.
    pub(crate) short: Option<&'static str>,
    pub(crate) long: &'static str,
}

impl WithValue {
    /// The value of this option, if `arg` is that. It can be the next word of `rest`, which is taken
    /// then.
    pub(crate) fn value(
        &self,
        arg: &str,
        rest: &mut impl Iterator<Item = String>,
    ) -> Result<Option<String>, String> {
        if arg == self.long || Some(arg) == self.short {
            let value = rest.next();
            return value
                .map(Some)
                .ok_or_else(|| format!("{arg} in its args has no value"));
        }
        Ok(joined(arg, self).map(str::to_owned))
    }
}

/// Takes `option` out of `args`, and returns its values. What comes after `--` is no option.
pub(crate) fn take(args: &mut Vec<String>, option: &WithValue) -> Result<Vec<String>, String> {
    let (mut values, mut others) = (Vec::new(), Vec::new());
    let mut rest = std::mem::take(args).into_iter();
    while let Some(arg) = rest.next() {
        if let Some(value) = option.value(&arg, &mut rest)? {
            values.push(value);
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
mod tests;
