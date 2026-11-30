use super::exec::skipped;
use super::*;

#[test]
fn a_kind_is_filled_from_the_arguments() {
    let a = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(
        fill_kind("cargo-{1}", "cargo", &a(&["test", "-p"])),
        "cargo-test"
    );
    assert_eq!(fill_kind("{0} {1}", "make", &a(&["all"])), "make-all");
    assert_eq!(fill_kind("{0}-{2}", "make", &a(&["all"])), "make");
    assert_eq!(fill_kind("ci", "x", &[]), "ci");
}

#[test]
fn only_and_skip() {
    let mut d = Shim::named("cargo");
    d.only = vec!["build".into(), "test".into()];
    d.skip = vec!["--version".into(), "/^--?h(elp)?$/".into()];
    let a = |v: &[&str]| v.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert!(!skipped(&d, &a(&["test", "-p", "x"])));
    assert!(skipped(&d, &a(&["fmt"])));
    assert!(skipped(&d, &a(&[])));
    assert!(skipped(&d, &a(&["build", "--help"])));
    assert!(skipped(&d, &a(&["test", "--version"])));
}

#[test]
fn a_definition_round_trips_and_mistakes_are_named() {
    let mut d = Shim::named("cargo");
    d.group = Some("rust".into());
    d.say = Say::Both;
    d.style = Style::Link;
    let t = d.table().unwrap();
    assert!(
        !t.contains_key("enabled") && !t.contains_key("real"),
        "defaults left out: {t:?}"
    );
    let mut back: Shim = Value::Table(t).try_into().unwrap();
    back.name = "cargo".into();
    assert_eq!(back, d);
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("s.toml");
    for (bad, word) in [
        ("[shims.\"a/b\"]\n", "not a program's name"),
        ("[shims.x]\nsay = \"loud\"\n", "loud"),
        ("[shims.x]\nreal = \"rel/x\"\n", "absolute"),
        ("[shims.x]\nkind = \"a/b\"\n", "kind"),
        ("[shims.x]\nskip = [\"/(/\"]\n", "not a pattern"),
        ("[shims.x]\ncolour = 1\n", "colour"),
        ("[shims.lt]\n", "not a program's name"),
        ("[[shim]]\nname = \"x\"\n", "[shims.cargo]"),
        ("[groups.g]\non = true\n", "on"),
    ] {
        std::fs::write(&f, bad).unwrap();
        let e = read_level(&f).unwrap_err().0;
        assert!(e.contains(word), "{bad:?}: {e}");
    }
}
