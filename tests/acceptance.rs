#[test]
fn binary_acceptance() {
    let contract = tempfile::NamedTempFile::new().expect("temporary OpenAPI document");
    std::fs::write(contract.path(), agentmux_rest::export()).expect("export the OpenAPI contract");
    let status = std::process::Command::new("python3")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("AGENTMUX_TEST_OPENAPI", contract.path())
        .args(["tests/acceptance.py", env!("CARGO_BIN_EXE_agentmux")])
        .status()
        .expect("python3 is required for binary acceptance tests");
    assert!(status.success(), "AgentMux binary acceptance failed");
}
