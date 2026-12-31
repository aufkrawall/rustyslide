use std::{
    cmp::Reverse,
    env,
    ffi::OsString,
    fmt::{self, Write as _},
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const ICON_PATH: &str = "assets/rustyslide.ico";
const INSTALLED_ROOTS_KEY: &str = r"HKLM\SOFTWARE\Microsoft\Windows Kits\Installed Roots";
const KIT_ROOT_VALUE: &str = "KitsRoot10";

#[cfg(target_arch = "aarch64")]
const HOST_ARCH_DIRS: &[&str] = &["arm64", "x64", "x86"];
#[cfg(target_arch = "x86_64")]
const HOST_ARCH_DIRS: &[&str] = &["x64", "x86"];
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
const HOST_ARCH_DIRS: &[&str] = &["x86"];

struct PackageInfo {
    name: String,
    version: String,
    number: [u16; 4],
}

impl PackageInfo {
    fn from_env() -> Self {
        Self {
            name: env::var("CARGO_PKG_NAME").expect("Cargo sets CARGO_PKG_NAME"),
            version: env::var("CARGO_PKG_VERSION").expect("Cargo sets CARGO_PKG_VERSION"),
            number: [
                version_part("CARGO_PKG_VERSION_MAJOR"),
                version_part("CARGO_PKG_VERSION_MINOR"),
                version_part("CARGO_PKG_VERSION_PATCH"),
                0,
            ],
        }
    }
}

fn version_part(name: &str) -> u16 {
    env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn required_env(name: &str) -> io::Result<OsString> {
    env::var_os(name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("Cargo did not set {name}")))
}

/// Generates and links the icon and version resource for the Windows executable.
pub fn embed() -> io::Result<()> {
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows resource embedding requires the MSVC target",
        ));
    }
    let manifest_dir = PathBuf::from(required_env("CARGO_MANIFEST_DIR")?);
    let out_dir = PathBuf::from(required_env("OUT_DIR")?);
    let compiler = find_resource_compiler()?.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "could not find rc.exe; install the Windows SDK or set RC_PATH to its path",
        )
    })?;
    let script_path = out_dir.join("rustyslide.rc");
    let binary_path = out_dir.join("rustyslide.res");
    fs::write(
        &script_path,
        resource_script(&PackageInfo::from_env(), ICON_PATH),
    )?;
    let output = Command::new(&compiler)
        .current_dir(&manifest_dir)
        .arg(prefixed_arg("/I", &manifest_dir))
        .arg(prefixed_arg("/fo", &binary_path))
        .arg(&script_path)
        .output()
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not run {}: {error}", compiler.display()),
            )
        })?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "rc.exe failed with {}:\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    println!("cargo:rustc-link-arg={}", binary_path.display());
    Ok(())
}

fn prefixed_arg(prefix: &str, path: &Path) -> OsString {
    let mut argument = OsString::from(prefix);
    argument.push(path.as_os_str());
    argument
}

fn find_resource_compiler() -> io::Result<Option<PathBuf>> {
    if let Some(path) = env::var_os("RC_PATH") {
        let path = PathBuf::from(path);
        return Ok(Some(if path.is_dir() {
            path.join("rc.exe")
        } else {
            path
        }));
    }
    if let Some(bin) = env::var_os("WindowsSdkVerBinPath")
        && let Some(compiler) = compiler_in_bin(Path::new(&bin), HOST_ARCH_DIRS)
    {
        return Ok(Some(compiler));
    }
    let output = match Command::new("reg.exe")
        .args([
            "query",
            INSTALLED_ROOTS_KEY,
            "/v",
            KIT_ROOT_VALUE,
            "/reg:32",
        ])
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !output.status.success() {
        return Ok(None);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(parse_reg_sz(&stdout, KIT_ROOT_VALUE)
        .and_then(|root| find_sdk_compiler(&root, HOST_ARCH_DIRS)))
}

fn parse_reg_sz(output: &str, value_name: &str) -> Option<PathBuf> {
    output.lines().find_map(|line| {
        let (name, value) = line.split_once("REG_SZ")?;
        (name.trim() == value_name).then_some(PathBuf::from(value.trim()))
    })
}

fn compiler_in_bin(bin: &Path, arch_dirs: &[&str]) -> Option<PathBuf> {
    let direct = bin.join("rc.exe");
    if direct.is_file() {
        return Some(direct);
    }
    arch_dirs
        .iter()
        .map(|arch| bin.join(arch).join("rc.exe"))
        .find(|path| path.is_file())
}

fn find_sdk_compiler(root: &Path, arch_dirs: &[&str]) -> Option<PathBuf> {
    let bin = root.join("bin");
    let mut versions = Vec::new();
    if let Ok(entries) = fs::read_dir(&bin) {
        for entry in entries.filter_map(Result::ok) {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let name = entry.file_name();
            if let Some(version) = name.to_str().and_then(sdk_version) {
                versions.push((version, entry.path()));
            }
        }
    }
    versions.sort_unstable_by_key(|a| Reverse(a.0));
    versions
        .iter()
        .find_map(|(_, dir)| compiler_in_bin(dir, arch_dirs))
        .or_else(|| compiler_in_bin(&bin, arch_dirs))
}

fn sdk_version(name: &str) -> Option<[u32; 4]> {
    let mut fields = name.split('.');
    let mut version = [0; 4];
    for part in &mut version {
        *part = fields.next()?.parse().ok()?;
    }
    fields.next().is_none().then_some(version)
}

fn resource_script(package: &PackageInfo, icon_path: &str) -> String {
    let mut script = String::new();
    write_resource_script(&mut script, package, icon_path)
        .expect("writing a resource script to a String cannot fail");
    script
}

fn write_resource_script(out: &mut String, package: &PackageInfo, icon_path: &str) -> fmt::Result {
    let [major, minor, patch, build] = package.number;
    writeln!(out, "#pragma code_page(65001)")?;
    writeln!(out, "1 VERSIONINFO")?;
    writeln!(out, "FILEVERSION {major}, {minor}, {patch}, {build}")?;
    writeln!(out, "PRODUCTVERSION {major}, {minor}, {patch}, {build}")?;
    writeln!(out, "FILEOS 0x40004")?;
    writeln!(out, "FILETYPE 0x1")?;
    writeln!(out, "FILESUBTYPE 0x0")?;
    writeln!(out, "FILEFLAGSMASK 0x3f")?;
    writeln!(out, "FILEFLAGS 0x0")?;
    writeln!(out, "{{")?;
    writeln!(out, "BLOCK \"StringFileInfo\"")?;
    writeln!(out, "{{")?;
    writeln!(out, "BLOCK \"000004b0\"")?;
    writeln!(out, "{{")?;
    writeln!(
        out,
        "VALUE \"FileDescription\", \"{}\"",
        escape_rc(&package.name)
    )?;
    writeln!(
        out,
        "VALUE \"FileVersion\", \"{}\"",
        escape_rc(&package.version)
    )?;
    writeln!(
        out,
        "VALUE \"ProductName\", \"{}\"",
        escape_rc(&package.name)
    )?;
    writeln!(
        out,
        "VALUE \"ProductVersion\", \"{}\"",
        escape_rc(&package.version)
    )?;
    writeln!(out, "}}")?;
    writeln!(out, "}}")?;
    writeln!(out, "BLOCK \"VarFileInfo\" {{")?;
    writeln!(out, "VALUE \"Translation\", 0x0, 0x04b0")?;
    writeln!(out, "}}")?;
    writeln!(out, "}}")?;
    writeln!(out, "1 ICON \"{}\"", escape_rc(icon_path))?;
    Ok(())
}

fn escape_rc(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\"\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = env::temp_dir().join(format!(
                "rustyslide-resource-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create test directory");
            Self(path)
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn resource_script_preserves_version_strings_and_icon() {
        let package = PackageInfo {
            name: "rustyslide".to_owned(),
            version: "0.2.0".to_owned(),
            number: [0, 2, 0, 0],
        };
        assert_eq!(
            resource_script(&package, ICON_PATH),
            concat!(
                "#pragma code_page(65001)\n",
                "1 VERSIONINFO\n",
                "FILEVERSION 0, 2, 0, 0\n",
                "PRODUCTVERSION 0, 2, 0, 0\n",
                "FILEOS 0x40004\n",
                "FILETYPE 0x1\n",
                "FILESUBTYPE 0x0\n",
                "FILEFLAGSMASK 0x3f\n",
                "FILEFLAGS 0x0\n",
                "{\n",
                "BLOCK \"StringFileInfo\"\n",
                "{\n",
                "BLOCK \"000004b0\"\n",
                "{\n",
                "VALUE \"FileDescription\", \"rustyslide\"\n",
                "VALUE \"FileVersion\", \"0.2.0\"\n",
                "VALUE \"ProductName\", \"rustyslide\"\n",
                "VALUE \"ProductVersion\", \"0.2.0\"\n",
                "}\n",
                "}\n",
                "BLOCK \"VarFileInfo\" {\n",
                "VALUE \"Translation\", 0x0, 0x04b0\n",
                "}\n",
                "}\n",
                "1 ICON \"assets/rustyslide.ico\"\n",
            )
        );
    }

    #[test]
    fn resource_strings_escape_quotes_backslashes_and_controls() {
        assert_eq!(escape_rc("a\\b\"c\n"), "a\\\\b\"\"c\\n");
    }

    #[test]
    fn registry_paths_keep_spaces() {
        let output = "    KitsRoot10    REG_SZ    C:\\Program Files (x86)\\Windows Kits\\10\\\n";
        assert_eq!(
            parse_reg_sz(output, "KitsRoot10"),
            Some(PathBuf::from("C:\\Program Files (x86)\\Windows Kits\\10\\"))
        );
    }

    #[test]
    fn sdk_versions_require_four_numeric_fields() {
        assert_eq!(sdk_version("10.0.26100.0"), Some([10, 0, 26100, 0]));
        assert_eq!(sdk_version("10.0.26100"), None);
        assert_eq!(sdk_version("10.0.x.0"), None);
        assert_eq!(sdk_version("10.0.26100.0-extra"), None);
    }

    #[test]
    fn newest_sdk_with_a_compiler_wins() {
        let temp = TestDir::new();
        let bin = temp.0.join("bin");
        let older = bin.join("10.0.22621.0").join("x64");
        let newer = bin.join("10.0.26100.0").join("x64");
        let empty = bin.join("10.0.99999.0").join("x64");
        fs::create_dir_all(&older).expect("create older SDK directory");
        fs::create_dir_all(&newer).expect("create newer SDK directory");
        fs::create_dir_all(&empty).expect("create empty SDK directory");
        fs::write(older.join("rc.exe"), b"").expect("write older compiler fixture");
        fs::write(newer.join("rc.exe"), b"").expect("write newer compiler fixture");
        assert_eq!(
            find_sdk_compiler(&temp.0, &["x64"]),
            Some(newer.join("rc.exe"))
        );
    }
}
