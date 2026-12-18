//! Windows bundle-target isolation and installer guard regressions.

#[test]
fn windows_bundle_cargo_build_uses_the_committed_lockfile() {
    let script = include_str!("../scripts/windows/build.ps1");
    assert!(
        script.contains(r#"$cargoArgs = @("build", "--locked", "--target-dir", $cargoTargetRoot,"#)
    );
}

#[cfg(windows)]
#[allow(dead_code)]
mod common;

#[cfg(windows)]
fn quote_powershell_path(path: &std::path::Path) -> String {
    path.display().to_string().replace('\'', "''")
}

#[cfg(windows)]
fn powershell_command(script: &str) -> std::process::Command {
    let mut command = std::process::Command::new("powershell");
    command.current_dir(env!("CARGO_MANIFEST_DIR")).args([
        "-NoProfile",
        "-ExecutionPolicy",
        "RemoteSigned",
        "-Command",
        script,
    ]);
    command
}

#[cfg(windows)]
fn run_powershell(script: &str) -> std::process::Output {
    powershell_command(script)
        .output()
        .expect("PowerShell script should run")
}

#[cfg(windows)]
fn installer_command(bundle: &std::path::Path, install: &std::path::Path) -> std::process::Command {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut command = std::process::Command::new("powershell");
    command
        .current_dir(repo)
        .args(["-NoProfile", "-ExecutionPolicy", "RemoteSigned", "-File"])
        .arg(repo.join("scripts/windows/install.ps1"))
        .arg("-BundleDir")
        .arg(bundle)
        .arg("-InstallDir")
        .arg(install)
        .arg("-NoUserPath");
    command
}

#[cfg(windows)]
fn bundle_target_root(base: &std::path::Path, backend: &str) -> std::path::PathBuf {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let toolchains = repo.join("scripts/windows/toolchains.ps1");
    let script = format!(
        ". '{}'; $repo = '{}'; $Backend = '{}'; $env:CARGO_TARGET_DIR = '{}'; Set-BundleCargoTargetDir; Write-Output (Get-CargoTargetRoot)",
        quote_powershell_path(&toolchains),
        quote_powershell_path(repo),
        backend,
        quote_powershell_path(base),
    );
    let output = run_powershell(&script);
    assert!(
        output.status.success(),
        "target resolution failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8(output.stdout).expect("PowerShell output should be UTF-8");
    std::path::PathBuf::from(
        stdout
            .lines()
            .rfind(|line| !line.trim().is_empty())
            .expect("target resolution should print a path")
            .trim(),
    )
}

#[cfg(windows)]
#[test]
fn bundle_targets_are_isolated_by_backend() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let base = repo.join(common::fixture_root("windows-bundle-guard", "target-root"));

    for backend in ["cpu", "cuda", "vulkan"] {
        assert_eq!(bundle_target_root(&base, backend), base.join(backend));
    }
}

#[cfg(windows)]
#[test]
fn vulkan_path_estimate_includes_the_backend_target_component() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let base = repo.join(common::fixture_root("windows-bundle-guard", "vulkan-path"));
    let toolchains = repo.join("scripts/windows/toolchains.ps1");
    let script = format!(
        ". '{}'; $repo = '{}'; $Profile = 'release'; $Backend = 'vulkan'; $script:BundleCargoTargetRoot = $null; $env:CARGO_TARGET_DIR = '{}'; $sample = Get-VulkanShaderObjectPathSample; $expected = [System.IO.Path]::GetFullPath((Join-Path $env:CARGO_TARGET_DIR 'vulkan')); if (-not $sample.Path.StartsWith($expected + '\\', [System.StringComparison]::OrdinalIgnoreCase)) {{ throw \"Path estimate omitted backend target component: $($sample.Path)\" }}",
        quote_powershell_path(&toolchains),
        quote_powershell_path(repo),
        quote_powershell_path(&base),
    );
    let output = run_powershell(&script);

    assert!(
        output.status.success(),
        "Vulkan path estimate failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
#[test]
fn gpu_builds_replace_an_inherited_cmake_generator_with_ninja() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let common = repo.join("scripts/windows/common.ps1");
    let toolchains = repo.join("scripts/windows/toolchains.ps1");
    let script = format!(
        ". '{}'; . '{}'; function Ensure-MsvcBuildEnvironment {{}}; function Ensure-NinjaAvailable {{}}; $Backend = 'vulkan'; $env:CMAKE_GENERATOR = 'Visual Studio 17 2022'; Configure-GpuBuildGenerator; if ($env:CMAKE_GENERATOR -ne 'Ninja') {{ throw 'GPU generator was not forced to Ninja' }}",
        quote_powershell_path(&common),
        quote_powershell_path(&toolchains),
    );
    let output = run_powershell(&script);

    assert!(
        output.status.success(),
        "GPU generator setup failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
#[test]
fn failed_bundle_build_restores_the_caller_environment() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let build = repo.join("scripts/windows/build.ps1");
    let root = repo.join(common::fixture_root(
        "windows-bundle-guard",
        "build-environment",
    ));
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let output = powershell_command(&format!(
        r#"
$ErrorActionPreference = 'Stop'
# Windows PowerShell can inherit an empty value but cannot set one itself.
$initial = [Environment]::GetEnvironmentVariables()
if ($initial['PARAKIT_BLAS'] -cne '') {{ throw 'Expected empty BLAS setting' }}
$root = '{}'
$env:CARGO_TARGET_DIR = Join-Path $root 'target'
$env:CUDA_PATH = $root
$env:Path = ''
function rustc {{}}
function cmake {{}}
function cl.exe {{}}
function link.exe {{}}
function ninja {{}}
function nvcc {{}}
function cargo {{
    if ($env:PARAKIT_BLAS -cne 'openblas' -or $env:PARAKIT_OPENBLAS_ROOT -cne $root -or
        $env:PARAKIT_BUNDLE_CUDA_DLLS -cne '1' -or $null -ne $env:CRISPASR_LIB_DIR -or
        $env:CMAKE_GENERATOR -cne 'Ninja') {{
        throw 'Build did not apply the requested environment'
    }}
    $global:LASTEXITCODE = 73
}}
$caller = @{{
    PARAKIT_BLAS = 'mkl'
    PARAKIT_OPENBLAS_ROOT = 'original-openblas'
    PARAKIT_BUNDLE_CUDA_DLLS = '0'
    CRISPASR_LIB_DIR = 'original-crispasr'
    CMAKE_GENERATOR = 'Visual Studio 17 2022'
}}
foreach ($mode in 'empty-blas', 'set', 'unset') {{
    foreach ($name in $caller.Keys) {{
        if ($mode -eq 'empty-blas' -and $name -eq 'PARAKIT_BLAS') {{ continue }}
        $value = if ($mode -eq 'set') {{ $caller[$name] }}
        Set-Item -LiteralPath "Env:\$name" -Value $value
    }}
    try {{
        & '{}' --backend cuda --bundle-cuda-dlls --blas openblas --openblas-root $root --no-submodules --no-install
        throw 'Build unexpectedly succeeded'
    }} catch {{
        if ($_.Exception.Message -cne 'cargo build failed with exit code 73') {{ throw }}
    }}
    foreach ($name in $caller.Keys) {{
        $expected = if ($mode -eq 'set') {{ $caller[$name] }} elseif ($mode -eq 'empty-blas' -and $name -eq 'PARAKIT_BLAS') {{ 'off' }}
        $actual = (Get-Item -LiteralPath "Env:\$name" -ErrorAction SilentlyContinue).Value
        if ($expected -cne $actual) {{ throw "Build did not restore $name after failure ($mode)" }}
    }}
}}
"#,
        quote_powershell_path(&root),
        quote_powershell_path(&build),
    ))
    .env("PARAKIT_BLAS", "")
    .output()
    .unwrap();
    assert!(
        output.status.success(),
        "bundle build probe failed: {output:?}"
    );
}

#[cfg(windows)]
#[test]
fn cuda_path_bin_is_added_before_nvcc_validation() {
    use std::fs;

    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = common::fixture_root("windows-bundle-guard", "cuda-path");
    let bin = root.join("bin");
    fs::create_dir_all(&bin).expect("CUDA bin fixture should be created");
    fs::write(bin.join("nvcc.exe"), b"").expect("nvcc fixture should be written");

    let common = repo.join("scripts/windows/common.ps1");
    let toolchains = repo.join("scripts/windows/toolchains.ps1");
    let script = format!(
        ". '{}'; . '{}'; $env:CUDA_PATH = '{}'; $env:Path = ''; Assert-CudaBuildReady; if (-not ($env:Path.Split(';') -contains '{}')) {{ throw 'CUDA bin was not added to PATH' }}",
        quote_powershell_path(&common),
        quote_powershell_path(&toolchains),
        quote_powershell_path(&root),
        quote_powershell_path(&bin),
    );
    let output = run_powershell(&script);

    assert!(
        output.status.success(),
        "CUDA_PATH setup failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(windows)]
#[test]
fn quantizer_only_checks_the_install_before_looking_for_build_tools() {
    let root = common::fixture_root("windows-bundle-guard", "quantizer-missing-install");
    std::fs::create_dir_all(&root).unwrap();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let build = repo.join("scripts/windows/build.ps1");
    let expected = repo.join(&root).join("missing");
    let output = run_powershell(&format!(
        "$env:Path = ''; Set-Location -LiteralPath '{}'; try {{ & '{}' --quantizer-only --install-dir '.\\missing' }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}",
        quote_powershell_path(&root),
        quote_powershell_path(&build),
    ));
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains(&format!(
            "No Parakit installation found at {}",
            expected.display()
        )),
        "{error}"
    );
    assert!(error.contains("--with-quantizer"), "{error}");
}

#[cfg(all(windows, target_env = "msvc", feature = "quantizer"))]
#[test]
fn installed_quantizer_reads_and_writes_unicode_paths() {
    let root = common::fixture_root("windows-bundle-guard", "quantizer-unicode");
    std::fs::create_dir_all(&root).unwrap();
    let input = root.join("模型-f16.gguf");
    let output = root.join("模型-q6_k.gguf");

    // An empty GGUF v3 still exercises both native file opens.
    let mut header = [0; 24];
    header[..8].copy_from_slice(b"GGUF\x03\0\0\0");
    std::fs::write(&input, header).unwrap();

    let result = std::process::Command::new(env!("CARGO_BIN_EXE_crispasr-quantize"))
        .arg(&input)
        .arg(&output)
        .arg("q6_k")
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(std::fs::read(output).unwrap().starts_with(b"GGUF"));
}

#[cfg(windows)]
#[test]
fn installer_adds_only_the_quantizer_to_an_existing_app() {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    let root = common::fixture_root("windows-bundle-guard", "quantizer-only");
    let bundle = root.join("bundle");
    let install = root.join("install");
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&install).unwrap();
    let app = install.join("parakit.exe");
    let runtime = install.join("runtime.dll");
    let incoming = bundle.join("crispasr-quantize.exe");
    let helper = install.join("crispasr-quantize.exe");
    fs::write(&app, b"installed app").unwrap();
    fs::write(&runtime, b"installed runtime").unwrap();
    fs::write(&incoming, b"quantizer").unwrap();
    let original_permissions = fs::metadata(&incoming).unwrap().permissions();
    let mut readonly_permissions = original_permissions.clone();
    readonly_permissions.set_readonly(true);
    fs::set_permissions(&incoming, readonly_permissions.clone()).unwrap();

    let installer =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/windows/install.ps1");
    let command = format!(
        "Set-Location -LiteralPath '{}'; & '{}' -BundleDir '.\\bundle' -InstallDir '.\\install' -QuantizerOnly -NoUserPath",
        quote_powershell_path(&root),
        quote_powershell_path(&installer),
    );
    let output = run_powershell(&command);
    assert!(output.status.success(), "installer failed: {output:?}");
    assert_eq!(fs::read(&helper).unwrap(), b"quantizer");
    assert!(!fs::metadata(&helper).unwrap().permissions().readonly());
    assert!(fs::metadata(&incoming).unwrap().permissions().readonly());
    assert_eq!(fs::read(&incoming).unwrap(), b"quantizer");
    // Existing helpers copied by older installers may be read-only.
    let mut helper_permissions = fs::metadata(&helper).unwrap().permissions();
    helper_permissions.set_readonly(true);
    fs::set_permissions(&helper, helper_permissions).unwrap();

    // A failed copy and a failed replacement both preserve the original.
    const FILE_SHARE_NONE: u32 = 0;
    const FILE_SHARE_READ: u32 = 1;
    fs::set_permissions(&incoming, original_permissions.clone()).unwrap();
    fs::write(&incoming, b"updated quantizer").unwrap();
    fs::set_permissions(&incoming, readonly_permissions).unwrap();
    for (path, share_mode) in [(&incoming, FILE_SHARE_NONE), (&helper, FILE_SHARE_READ)] {
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(share_mode)
            .open(path)
            .unwrap();
        let output = run_powershell(&command);
        drop(held);
        assert!(!output.status.success(), "{output:?}");
        assert!(fs::metadata(&helper).unwrap().permissions().readonly());
        assert_eq!(fs::read(&helper).unwrap(), b"quantizer");
        assert_eq!(fs::read_dir(&install).unwrap().count(), 3);
    }

    let output = run_powershell(&command);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(&helper).unwrap(), b"updated quantizer");
    assert!(!fs::metadata(&helper).unwrap().permissions().readonly());
    assert!(fs::metadata(&incoming).unwrap().permissions().readonly());
    assert_eq!(fs::read(&incoming).unwrap(), b"updated quantizer");
    fs::set_permissions(&incoming, original_permissions).unwrap();
    fs::remove_file(&incoming).unwrap();
    fs::create_dir(&incoming).unwrap();
    let output = run_powershell(&command);
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("missing the quantizer file"));
    assert_eq!(fs::read(&helper).unwrap(), b"updated quantizer");
    assert_eq!(fs::read(&app).unwrap(), b"installed app");
    assert_eq!(fs::read(&runtime).unwrap(), b"installed runtime");
    assert_eq!(fs::read_dir(&install).unwrap().count(), 3);
}

#[cfg(windows)]
#[test]
fn installer_refuses_unmarked_custom_destination() {
    use std::fs;

    let root = common::fixture_root("windows-bundle-guard", "unmarked-non-empty");
    let bundle = root.join("bundle");
    let install = root.join("install");
    fs::create_dir_all(&bundle).expect("bundle dir should be created");
    fs::create_dir_all(&install).expect("install dir should be created");

    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"cpu"}"#,
    )
    .expect("manifest should be written");
    fs::write(bundle.join("parakit.exe"), b"").expect("dummy exe should be written");
    fs::write(install.join("ggml-cuda.dll"), b"stale").expect("stale dll should be written");

    let output = installer_command(&bundle, &install)
        .output()
        .expect("install.ps1 should run");

    assert!(!output.status.success());
    let output_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output_text.contains(
            "Refusing to install into existing non-empty custom directory without .parakit-install marker"
        ),
        "unexpected installer output: {output_text}"
    );
    assert!(!install.join(".parakit-install").exists());
    assert_eq!(
        fs::read(install.join("ggml-cuda.dll")).expect("stale dll should remain untouched"),
        b"stale"
    );
}

#[cfg(windows)]
#[test]
fn installer_replaces_unmarked_default_bundle_and_removes_stale_backend_files() {
    use std::fs;

    let root = common::fixture_root("windows-bundle-guard", "unmarked-default-switch");
    let local_app_data = root.join("local-app-data");
    let bundle = root.join("bundle");
    let install = local_app_data.join("Programs").join("parakit");
    fs::create_dir_all(&bundle).expect("bundle dir should be created");
    fs::create_dir_all(&install).expect("install dir should be created");

    let parakit = std::path::Path::new(env!("CARGO_BIN_EXE_parakit"));
    fs::copy(parakit, bundle.join("parakit.exe")).expect("test binary should enter bundle");
    fs::copy(parakit, install.join("parakit.exe")).expect("test binary should enter install");
    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"vulkan"}"#,
    )
    .expect("incoming manifest should be written");
    fs::write(
        install.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe","ggml-cuda.dll"],"accelerator":"cuda"}"#,
    )
    .expect("installed manifest should be written");
    fs::write(install.join("ggml-cuda.dll"), b"stale")
        .expect("stale backend dll should be written");
    let quantizer = install.join("crispasr-quantize.exe");
    fs::write(&quantizer, b"existing add-on").unwrap();

    let output = installer_command(&bundle, &install)
        .env("LOCALAPPDATA", &local_app_data)
        .output()
        .expect("install.ps1 should run");

    let output_text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success(),
        "default bundle switch should succeed: {output_text}"
    );
    assert!(
        output_text.contains("Replacing existing install directory:"),
        "default bundle switch should announce its replacement: {output_text}"
    );
    assert!(install.join(".parakit-install").is_file());
    assert!(!install.join("ggml-cuda.dll").exists());
    assert_eq!(fs::read(&quantizer).unwrap(), b"existing add-on");
    let manifest = fs::read_to_string(install.join("parakit-runtime-manifest.json"))
        .expect("installed manifest should be readable");
    assert!(manifest.contains(r#""accelerator":"vulkan""#));

    fs::write(bundle.join("crispasr-quantize.exe"), b"bundled update").unwrap();
    let output = installer_command(&bundle, &install)
        .env("LOCALAPPDATA", &local_app_data)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(&quantizer).unwrap(), b"bundled update");

    let incoming = bundle.join("crispasr-quantize.exe");
    fs::remove_file(&incoming).unwrap();
    fs::create_dir(incoming).unwrap();
    let output = installer_command(&bundle, &install)
        .env("LOCALAPPDATA", &local_app_data)
        .output()
        .unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("quantizer must be a file"));
    assert_eq!(fs::read(&quantizer).unwrap(), b"bundled update");
}

#[cfg(windows)]
#[test]
fn installer_preserves_existing_bundle_when_staged_smoke_fails() {
    use std::fs;

    let root = common::fixture_root("windows-bundle-guard", "failed-staged-smoke");
    let local_app_data = root.join("local-app-data");
    let bundle = root.join("bundle");
    let install = local_app_data.join("Programs").join("parakit");
    fs::create_dir_all(&bundle).expect("bundle dir should be created");
    fs::create_dir_all(&install).expect("install dir should be created");

    let parakit = std::path::Path::new(env!("CARGO_BIN_EXE_parakit"));
    fs::copy(parakit, install.join("parakit.exe")).expect("working executable should be installed");
    fs::write(install.join("keep.txt"), b"previous install")
        .expect("previous install sentinel should be written");
    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"cpu"}"#,
    )
    .expect("manifest should be written");
    fs::write(bundle.join("parakit.exe"), b"not a Windows executable")
        .expect("broken incoming executable should be written");

    let output = installer_command(&bundle, &install)
        .env("LOCALAPPDATA", &local_app_data)
        .output()
        .expect("install.ps1 should run");

    assert!(!output.status.success());
    assert_eq!(
        fs::read(install.join("keep.txt")).expect("previous install should remain in place"),
        b"previous install"
    );
    let leftovers = fs::read_dir(install.parent().unwrap())
        .expect("install parent should remain readable")
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.contains(".installing-") || name.contains(".backup-"))
        .collect::<Vec<_>>();
    assert!(leftovers.is_empty(), "staging leftovers: {leftovers:?}");
}

#[cfg(windows)]
#[test]
fn installer_preserves_the_complete_previous_install_when_a_file_is_locked() {
    use std::fs;
    use std::os::windows::fs::OpenOptionsExt;

    let root = common::fixture_root("windows-bundle-guard", "locked-install");
    let bundle = root.join("bundle");
    let install = root.join("install");
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&install).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_parakit"), bundle.join("parakit.exe")).unwrap();
    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"cpu"}"#,
    )
    .unwrap();
    let previous = [
        (".parakit-install", "parakit windows install"),
        ("crispasr-quantize.exe", "installed helper"),
        ("z-locked-runtime.dll", "runtime in use"),
    ];
    for (name, bytes) in previous {
        fs::write(install.join(name), bytes).unwrap();
    }
    const FILE_SHARE_READ: u32 = 1;
    let locked_file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .open(install.join("z-locked-runtime.dll"))
        .unwrap();
    let output = installer_command(&bundle, &install).output().unwrap();
    drop(locked_file);

    assert!(!output.status.success(), "{output:?}");
    for (name, bytes) in previous {
        assert_eq!(fs::read_to_string(install.join(name)).unwrap(), bytes);
    }
    assert!(!install.join("parakit.exe").exists());
    assert_eq!(fs::read_dir(root).unwrap().count(), 2);
}

#[cfg(windows)]
#[test]
fn installer_keeps_the_replacement_if_backup_cleanup_fails() {
    use std::fs;

    let root = common::fixture_root("windows-bundle-guard", "failed-backup-cleanup");
    let bundle = root.join("bundle");
    let install = root.join("install");
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&install).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_parakit"), bundle.join("parakit.exe")).unwrap();
    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"cpu"}"#,
    )
    .unwrap();
    fs::write(install.join(".parakit-install"), "parakit windows install").unwrap();
    fs::write(install.join("old-only.txt"), "previous install").unwrap();
    let installer =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/windows/install.ps1");
    let output = run_powershell(&format!(
        r#"
function Remove-Item {{
    param([string]$LiteralPath, [switch]$Recurse, [switch]$Force)
    if ((Split-Path -Parent $LiteralPath) -eq (Get-Location).Path -and
        (Split-Path -Leaf $LiteralPath) -like '.install.backup-*') {{
        Microsoft.PowerShell.Management\Remove-Item -LiteralPath (Join-Path $LiteralPath 'old-only.txt')
        throw 'simulated backup cleanup failure'
    }}
    Microsoft.PowerShell.Management\Remove-Item -LiteralPath $LiteralPath -Recurse:$Recurse -Force:$Force
}}
Set-Location -LiteralPath '{}'
& '{}' -BundleDir '.\bundle' -InstallDir '.\install' -NoUserPath
"#,
        quote_powershell_path(&root),
        quote_powershell_path(&installer),
    ));
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("obsolete backup"));
    assert!(root.join("install/parakit.exe").is_file());
    assert!(!root.join("install/old-only.txt").exists());
    assert!(!root.read_dir().unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".installing-")
    }));
}

#[cfg(windows)]
#[test]
fn installer_reports_signed_loader_exit_codes() {
    use std::fs;

    let root = common::fixture_root("windows-bundle-guard", "signed-loader-exit");
    let bundle = root.join("bundle");
    let install = root.join("install");
    fs::create_dir_all(&bundle).unwrap();
    fs::create_dir_all(&install).unwrap();
    fs::write(install.join(".parakit-install"), "parakit windows install").unwrap();
    fs::write(install.join("keep.txt"), "previous install").unwrap();
    fs::write(
        bundle.join("parakit-runtime-manifest.json"),
        r#"{"required_files":["parakit.exe"],"accelerator":"cpu"}"#,
    )
    .unwrap();
    let source = root.join("main.rs");
    fs::write(
        &source,
        r#"fn main() {
    std::process::exit(std::env::var("PARAKIT_INSTALL_TEST_EXIT").unwrap().parse().unwrap());
}"#,
    )
    .unwrap();
    let compiled = std::process::Command::new("rustc")
        .arg(&source)
        .arg("-o")
        .arg(bundle.join("parakit.exe"))
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "probe compile failed: {compiled:?}"
    );

    for (code, expected) in [
        (
            "-1073741819",
            "loader smoke test failed with exit code -1073741819",
        ),
        ("-1073741515", "0xC0000135 (STATUS_DLL_NOT_FOUND)"),
    ] {
        let output = installer_command(&bundle, &install)
            .env("PARAKIT_INSTALL_TEST_EXIT", code)
            .output()
            .unwrap();
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success());
        assert!(diagnostic.contains(expected), "{code}: {diagnostic}");
        assert_eq!(
            fs::read_to_string(install.join("keep.txt")).unwrap(),
            "previous install"
        );
    }
}
