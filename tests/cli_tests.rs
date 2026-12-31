use std::os::unix::fs::PermissionsExt;

use mobi::cli::{LaunchConfig, validate_pdf_path};
use mobi::detach::spawn_executable_detached;
use mobi::error::MobiError;
use tempfile::TempDir;

#[test]
fn validates_existing_pdf_with_spaces_and_rejects_invalid_inputs() {
    let dir = TempDir::new().unwrap();

    // Missing file
    let missing = dir.path().join("does_not_exist.pdf");
    assert!(matches!(
        validate_pdf_path(&missing, None),
        Err(MobiError::FileNotFound(_))
    ));

    // Directory instead of file
    assert!(matches!(
        validate_pdf_path(dir.path(), None),
        Err(MobiError::NotAFile(_))
    ));

    // Non-PDF file
    let txt_path = dir.path().join("notes.txt");
    std::fs::write(&txt_path, b"not a pdf").unwrap();
    assert!(matches!(
        validate_pdf_path(&txt_path, None),
        Err(MobiError::PdfOpen { .. })
    ));

    // Valid PDF with spaces in filename and 1-indexed --page conversion
    let pdf_path = dir.path().join("my resume final.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\n%%EOF\n").unwrap();
    let cfg = validate_pdf_path(&pdf_path, Some(3)).unwrap();
    assert_eq!(cfg.initial_page, Some(2));
    assert!(cfg.pdf_path.ends_with("my resume final.pdf"));
}

#[test]
fn detached_launcher_returns_on_ready_and_propagates_startup_errors() {
    let dir = TempDir::new().unwrap();
    let pdf_path = dir.path().join("space file.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.7\n%%EOF\n").unwrap();

    // Helper script simulating detached child signaling OK then sleeping in background.
    let ok_script = dir.path().join("ok_child.sh");
    std::fs::write(
        &ok_script,
        "#!/bin/sh\nfd=\"\"\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"--startup-fd\" ]; then fd=\"$2\"; shift 2; else shift; fi\ndone\nprintf 'OK\\n' >&\"$fd\"\neval \"exec $fd>&-\"\nsleep 2 &\n",
    )
    .unwrap();
    std::fs::set_permissions(&ok_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let cfg = LaunchConfig {
        pdf_path: pdf_path.clone(),
        initial_page: Some(0),
        foreground: false,
        detached: false,
        startup_fd: None,
    };
    assert!(spawn_executable_detached(&ok_script, &cfg).is_ok());

    // Helper script simulating startup error propagation back to terminal launcher.
    let err_script = dir.path().join("err_child.sh");
    std::fs::write(
        &err_script,
        "#!/bin/sh\nfd=\"\"\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = \"--startup-fd\" ]; then fd=\"$2\"; shift 2; else shift; fi\ndone\nprintf 'ERR:corrupt pdf stream' >&\"$fd\"\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&err_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let err = spawn_executable_detached(&err_script, &cfg)
        .unwrap_err()
        .to_string();
    assert!(err.contains("corrupt pdf stream"), "got: {err}");
}
