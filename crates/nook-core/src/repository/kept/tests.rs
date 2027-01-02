use super::*;

#[test]
fn each_repository_keeps_its_last_answers() {
    let kept = Kept::new();
    let repos: Vec<PathBuf> = (0..200).map(|number| number.to_string().into()).collect();
    for (number, repo) in repos.iter().enumerate() {
        kept.keep(repo, 1, number);
    }
    for (number, repo) in repos.iter().enumerate() {
        assert_eq!(kept.get(repo, &1), Some(number));
        assert_eq!(kept.get(repo, &2), None);
    }

    let repo = &repos[0];
    for answer in 0..100 {
        kept.keep(repo, 2, answer);
    }
    assert_eq!(
        (kept.get(repo, &1), kept.get(repo, &2)),
        (Some(0), Some(99))
    );
    for key in 3..100 {
        kept.keep(repo, key, 0);
    }
    assert_eq!(kept.get(repo, &1), None);
    assert_eq!(kept.0.lock().unwrap()[repo].len(), EACH);
}
