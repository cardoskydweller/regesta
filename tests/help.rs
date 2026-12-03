use std::process::Command;

#[test]
fn help_prints_the_usage_on_stdout_and_exits_0() {
    let out = Command::new(env!("CARGO_BIN_EXE_regesta")).arg("--help").output().unwrap();
    assert_eq!(out.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("usage: regesta"));
}
