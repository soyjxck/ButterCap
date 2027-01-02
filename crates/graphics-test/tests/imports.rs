//! The compatibility checks depend on when each renderer maps its graphics DLLs.

// Import tables store DLL names as ASCII. Names passed to LoadLibraryW are UTF-16.
fn imports(exe: &str, dll: &str) -> bool {
    let bytes = std::fs::read(exe).unwrap();
    bytes
        .windows(dll.len())
        .any(|name| name.eq_ignore_ascii_case(dll.as_bytes()))
}

#[test]
fn the_late_renderer_imports_no_graphics_dll() {
    for dll in ["dxgi.dll", "d3d9.dll", "d3d11.dll"] {
        assert!(!imports(env!("CARGO_BIN_EXE_late_test"), dll), "{dll}");
        // Windows maps these for the normal renderer before it starts, which
        // also makes it pick up a managed proxy beside its EXE.
        assert!(imports(env!("CARGO_BIN_EXE_graphics_test"), dll), "{dll}");
    }
}
