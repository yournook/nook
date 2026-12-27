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
