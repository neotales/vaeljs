//! `add` and `install` argument parsing and dispatch for `vjs`.
//!
//! The npm orchestrator lives in `vaeljs-npm`. This module only parses argv,
//! builds the registry client, and prints. Production fetches use
//! `RemoteNpmRegistry::with_client_and_npmrc` and the HTTPS-only `RemoteClient`.
//! `VAELJS_ALLOW_REMOTE` is ignored: network is allowed unless `--offline` or
//! `--frozen-lockfile` is set.

#![forbid(unsafe_code)]

#[cfg(feature = "npm")]
use std::ffi::OsString;
#[cfg(feature = "npm")]
use std::path::PathBuf;
#[cfg(feature = "npm")]
use std::process::ExitCode;

#[cfg(feature = "npm")]
use crate::ConfigChoice;
#[cfg(feature = "npm")]
use crate::EXIT_RUNTIME_FAILURE;
#[cfg(feature = "npm")]
use crate::NpmFlags;
#[cfg(feature = "npm")]
use crate::startup_failure;

pub(crate) fn is_lifecycle_switch(arg: &std::ffi::OsStr) -> bool {
    let name = arg.as_encoded_bytes().split(|byte| *byte == b'=').next();
    matches!(
        name,
        Some(b"--allow-scripts" | b"--deny-lifecycle-scripts" | b"--script-key")
    )
}

pub(crate) const LIFECYCLE_POSITION: &str =
    "lifecycle policy options are only accepted after `add` or `install` and before `--`";

/// Parsed `add` arguments.
#[cfg(feature = "npm")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AddArgs {
    pub policy: vaeljs_npm::LifecyclePolicy,
    /// Manifest selection. `--no-config` is rejected.
    pub config: ConfigChoice,
    /// Resolve only from `vael.lock` and the CAS.
    pub offline: bool,
    /// Auto-install missing required peers (`--no-peer` sets `false`).
    pub auto_install_peers: bool,
    /// Write `package.json` `devDependencies`.
    pub dev: bool,
    /// Import-map key override.
    pub name: Option<String>,
    /// Package name used only when creating `vael.jsonc`.
    pub package_name: Option<String>,
    /// Package specifiers, in order.
    pub specifiers: Vec<String>,
}

/// Parsed `install` arguments. Positionals are rejected before this is built.
#[cfg(feature = "npm")]
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct InstallArgs {
    pub policy: vaeljs_npm::LifecyclePolicy,
    /// Manifest selection.
    pub config: ConfigChoice,
    /// Do not use the network and do not write `vael.lock`.
    pub offline: bool,
    /// Refuse missing pins and do not write `vael.lock`.
    pub frozen_lockfile: bool,
    /// Auto-install missing required peers (`--no-peer` sets `false`).
    pub auto_install_peers: bool,
}

/// Flags that may appear before the `add` subcommand.
#[derive(Default)]
pub(crate) struct AddPrefix {
    /// `--dev` / `-D` seen before the subcommand.
    pub dev: bool,
    /// `--name` seen before the subcommand.
    pub name: Option<String>,
    /// `--package-name` seen before the subcommand.
    pub package_name: Option<String>,
}

impl AddPrefix {
    pub(crate) fn is_set(&self) -> bool {
        self.dev || self.name.is_some() || self.package_name.is_some()
    }
}

/// Help text for `add -h` / `add --help`.
pub(crate) fn add_help(prog_name: &str) -> String {
    format!(
        "\
{prog_name} add
Add packages to the manifest and pin them in vael.lock.

Usage:
  {prog_name} add [options] <specifier>...

Options:
  --config <path>      edit vael.jsonc, vael.json, or package.json
  --name <key>         import-map key (vael.jsonc or vael.json)
  --package-name <n>   package name when creating vael.jsonc
  --dev, -D            write package.json devDependencies
  --offline            use only vael.lock and the cache
  --no-peer            do not auto-install missing peer dependencies
  --deny-lifecycle-scripts   reject any dependency declaring lifecycle hooks
  --allow-scripts[=LIST]    require signed authorization; execution unavailable
  --script-key=<hex>        Ed25519 public key (required with allow)
  -h, --help           show this help

A bare name (`is-number`, `pkg@1.2.3`, `@scope/pkg@^2`) is an `npm:` package.
`jsr:` is pinned in vael.lock. `github:` and `gh:` install public packages.
Hooks are ignored by default. Bare `add --allow-scripts a` selects all hooks
in the graph added by `a`. Use `--allow-scripts=a,@org/b@1.2.3` to select packages.
Nothing creates node_modules.
Inside a vael.jsonc workspace, a single vael.lock lives beside the workspace root manifest.

Docs: https://vaeljs.com/cli/commands/
"
    )
}

/// Help text for `install -h` / `install --help`.
pub(crate) fn install_help(prog_name: &str) -> String {
    format!(
        "\
{prog_name} install
Cache the dependencies the manifest already declares.

Usage:
  {prog_name} install [options]

Options:
  --config <path>      read vael.jsonc, vael.json, or package.json
  --frozen-lockfile    fail if vael.lock does not already pin every dependency
  --offline            use only vael.lock and the cache
  --no-peer            do not auto-install missing peer dependencies
  --deny-lifecycle-scripts   reject any dependency declaring lifecycle hooks
  --allow-scripts[=LIST]    require signed authorization; execution unavailable
  --script-key=<hex>        Ed25519 public key (required with allow)
  -h, --help           show this help

`install` takes no package arguments. Use `{prog_name} add` to add one.
`install` does not prune vael.lock and does not write the manifest.
Hooks are ignored by default. Signed allow requires an existing vael.lock v2
and a detached vael.scripts.lock. Nothing creates node_modules.
Inside a vael.jsonc workspace, a single vael.lock lives beside the workspace root manifest.

Docs: https://vaeljs.com/cli/commands/
"
    )
}

/// Parses arguments after the `add` subcommand.
#[cfg(feature = "npm")]
pub(crate) fn parse_add_args(
    args: &[OsString],
    mut config: ConfigChoice,
    npm: NpmFlags,
    prefix: AddPrefix,
) -> Result<AddArgs, String> {
    if npm.frozen_lockfile {
        return Err(
            "`add` updates vael.lock; --frozen-lockfile is only valid on install".to_owned(),
        );
    }
    if matches!(config, ConfigChoice::Disabled) {
        return Err("`add` requires a manifest target".to_owned());
    }
    let mut dev = prefix.dev;
    let mut name = prefix.name;
    let mut package_name = prefix.package_name;
    let mut offline = npm.offline;
    let mut auto_install_peers = npm.auto_install_peers;
    let mut specifiers = Vec::new();
    let mut lifecycle = vaeljs_npm::LifecycleArgs::default();
    let mut after_double_dash = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err("add arguments must be valid UTF-8".to_owned());
        };
        if !after_double_dash && value == "--" {
            after_double_dash = true;
            index += 1;
            continue;
        }
        if !after_double_dash && lifecycle.push(value)? {
            index += 1;
            continue;
        }
        if !after_double_dash && matches!(value, "--allow-remote" | "--no-allow-remote") {
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--offline" {
            offline = true;
            index += 1;
            continue;
        }
        if !after_double_dash && matches!(value, "--dev" | "-D") {
            dev = true;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--frozen-lockfile" {
            return Err(
                "`add` updates vael.lock; --frozen-lockfile is only valid on install".to_owned(),
            );
        }
        if !after_double_dash && value == "--no-peer" {
            auto_install_peers = false;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-config" {
            return Err("`add` requires a manifest target".to_owned());
        }
        if !after_double_dash && value == "--no-npm" {
            return Err("`add` cannot be combined with `--no-npm`".to_owned());
        }
        if !after_double_dash && value == "--config" {
            let path = args
                .get(index + 1)
                .ok_or_else(|| "`--config` requires a path".to_owned())?;
            config.set_explicit(PathBuf::from(path))?;
            index += 2;
            continue;
        }
        if !after_double_dash && let Some(path) = value.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_owned());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--name" {
            let key = args
                .get(index + 1)
                .and_then(|arg| arg.to_str())
                .ok_or_else(|| "`--name` requires an import key".to_owned())?;
            if name.is_some() {
                return Err("`--name` cannot be specified more than once".to_owned());
            }
            name = Some(key.to_owned());
            index += 2;
            continue;
        }
        if !after_double_dash && let Some(key) = value.strip_prefix("--name=") {
            if name.is_some() {
                return Err("`--name` cannot be specified more than once".to_owned());
            }
            name = Some(key.to_owned());
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--package-name" {
            let pkg = args
                .get(index + 1)
                .and_then(|arg| arg.to_str())
                .ok_or_else(|| "`--package-name` requires `@scope/name`".to_owned())?;
            if package_name.is_some() {
                return Err("`--package-name` cannot be specified more than once".to_owned());
            }
            package_name = Some(pkg.to_owned());
            index += 2;
            continue;
        }
        if !after_double_dash && let Some(pkg) = value.strip_prefix("--package-name=") {
            if package_name.is_some() {
                return Err("`--package-name` cannot be specified more than once".to_owned());
            }
            package_name = Some(pkg.to_owned());
            index += 1;
            continue;
        }
        if !after_double_dash && (value == "--allow-native" || value.starts_with("--allow-native="))
        {
            return Err("`add` does not accept `--allow-native`".to_owned());
        }
        if !after_double_dash && value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        specifiers.push(normalize_add_specifier(value)?);
        index += 1;
    }
    if specifiers.is_empty() {
        return Err("`add` requires at least one package specifier".to_owned());
    }
    Ok(AddArgs {
        policy: lifecycle.finish()?,
        config,
        offline,
        auto_install_peers,
        dev,
        name,
        package_name,
        specifiers,
    })
}

/// Parses arguments after the `install` subcommand.
///
/// A positional is the spec diagnostic, not a feature error.
#[cfg(feature = "npm")]
pub(crate) fn parse_install_args(
    args: &[OsString],
    mut config: ConfigChoice,
    mut offline: bool,
    mut frozen_lockfile: bool,
    mut auto_install_peers: bool,
) -> Result<InstallArgs, String> {
    let mut lifecycle = vaeljs_npm::LifecycleArgs::default();
    let mut after_double_dash = false;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        let Some(value) = arg.to_str() else {
            return Err(install_positionals());
        };
        if !after_double_dash && value == "--" {
            after_double_dash = true;
            index += 1;
            continue;
        }
        if !after_double_dash && lifecycle.push(value)? {
            index += 1;
            continue;
        }
        if !after_double_dash && matches!(value, "--allow-remote" | "--no-allow-remote") {
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--offline" {
            offline = true;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--frozen-lockfile" {
            frozen_lockfile = true;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-peer" {
            auto_install_peers = false;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-config" {
            config.set_disabled()?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--config" {
            let path = args
                .get(index + 1)
                .ok_or_else(|| "`--config` requires a path".to_owned())?;
            config.set_explicit(PathBuf::from(path))?;
            index += 2;
            continue;
        }
        if !after_double_dash && let Some(path) = value.strip_prefix("--config=") {
            if path.is_empty() {
                return Err("`--config` requires a non-empty path".to_owned());
            }
            config.set_explicit(PathBuf::from(path))?;
            index += 1;
            continue;
        }
        if !after_double_dash && value == "--no-npm" {
            return Err("`install` cannot be combined with `--no-npm`".to_owned());
        }
        if !after_double_dash && (value == "--allow-native" || value.starts_with("--allow-native="))
        {
            return Err("`install` does not accept `--allow-native`".to_owned());
        }
        if !after_double_dash && value.starts_with('-') {
            return Err(format!("unknown option `{value}`"));
        }
        return Err(install_positionals());
    }
    Ok(InstallArgs {
        policy: lifecycle.finish()?,
        config,
        offline,
        frozen_lockfile,
        auto_install_peers,
    })
}

/// Turns one `add` argument into a specifier `vaeljs-npm` can parse.
///
/// A token with no `:` before the first `/` is an npm package name, optionally
/// with `@range`, and is prefixed with `npm:`. Explicit `npm:`, `jsr:`,
/// `github:`, and `gh:` are unchanged. Any other scheme, including `http:`,
/// `https:`, and `file:`, is rejected. The argument is not included in the
/// error.
#[cfg(feature = "npm")]
fn normalize_add_specifier(raw: &str) -> Result<String, String> {
    if raw.is_empty() || raw.len() > 2048 {
        return Err("package specifier is empty or too long".to_owned());
    }
    if raw
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("package specifier contains whitespace or a control character".to_owned());
    }
    if let Some(scheme) = explicit_scheme(raw)? {
        return match scheme {
            "npm" | "jsr" | "github" | "gh" => Ok(raw.to_owned()),
            _ => Err(
                "add does not accept this scheme; use `npm:`, `jsr:`, `github:`, or `gh:`"
                    .to_owned(),
            ),
        };
    }
    validate_bare_npm(raw)?;
    Ok(format!("npm:{raw}"))
}

/// A `:` before the first `/` is a scheme. `@scope/pkg@1` has no scheme.
///
/// A colon that is not an alphabetic scheme is rejected rather than treated as
/// a bare npm name.
#[cfg(feature = "npm")]
fn explicit_scheme(raw: &str) -> Result<Option<&str>, String> {
    let Some(index) = raw.find([':', '/']) else {
        return Ok(None);
    };
    if raw.as_bytes()[index] != b':' || index == 0 {
        return Ok(None);
    }
    let scheme = &raw[..index];
    if scheme.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        return Ok(Some(scheme));
    }
    Err("add does not accept this scheme; use `npm:`, `jsr:`, `github:`, or `gh:`".to_owned())
}

#[cfg(feature = "npm")]
fn validate_bare_npm(raw: &str) -> Result<(), String> {
    if raw.contains('\\') || raw.contains("..") || raw.starts_with('.') || raw.starts_with('/') {
        return Err("package specifier must be an npm package name, not a path".to_owned());
    }
    let parsed = vaeljs_npm::NpmSpecifier::parse(&format!("npm:{raw}")).map_err(|_| {
        "package specifier must be `name[@range]` or `@scope/name[@range]`".to_owned()
    })?;
    if parsed.subpath().is_some() {
        return Err(
            "add a package, then import the subpath; this specifier names a file".to_owned(),
        );
    }
    Ok(())
}

/// The diagnostic for `install <specifier>`.
pub(crate) fn install_positionals() -> String {
    "`install` takes no package arguments.\nTo add a dependency, use `vjs add <specifier>`.\nTo cache what the manifest already declares, use `vjs install`."
        .to_owned()
}

/// True when `install` argv contains a package argument.
///
/// `--config <path>` is a flag value. The path does not start with `-`, so a
/// dash-only scan would reject a valid install before the flag parser runs.
pub(crate) fn install_has_positional(args: &[std::ffi::OsString]) -> bool {
    let mut index = 0;
    let mut after_double_dash = false;
    while index < args.len() {
        let Some(value) = args[index].to_str() else {
            return true;
        };
        if !after_double_dash && value == "--" {
            after_double_dash = true;
            index += 1;
            continue;
        }
        if after_double_dash || !value.starts_with('-') {
            return true;
        }
        if value == "--config" {
            index += 2;
            continue;
        }
        index += 1;
    }
    false
}

/// Runs `add` and prints the report.
#[cfg(feature = "npm")]
pub(crate) fn run_add(prog_name: &str, args: &AddArgs) -> ExitCode {
    match execute_add(args) {
        Ok(report) => print_report(&report),
        Err(err) => fail(prog_name, err),
    }
}

/// Runs `install` and prints warnings.
#[cfg(feature = "npm")]
pub(crate) fn run_install(prog_name: &str, args: &InstallArgs) -> ExitCode {
    match execute_install(args) {
        Ok(report) => print_report(&report),
        Err(err) => fail(prog_name, err),
    }
}

#[cfg(feature = "npm")]
fn print_report(report: &vaeljs_npm::InstallReport) -> ExitCode {
    print!("{}", report.stdout);
    eprint!("{}", report.stderr);
    ExitCode::SUCCESS
}

#[cfg(feature = "npm")]
fn fail(prog_name: &str, err: vaeljs_npm::InstallFailure) -> ExitCode {
    if err.is_usage() {
        startup_failure(prog_name, &err.to_string())
    } else {
        eprintln!("{prog_name}: {err}");
        ExitCode::from(EXIT_RUNTIME_FAILURE)
    }
}

#[cfg(feature = "npm")]
fn execute_add(args: &AddArgs) -> Result<vaeljs_npm::InstallReport, vaeljs_npm::InstallFailure> {
    let cwd = std::env::current_dir().map_err(|_| {
        vaeljs_npm::InstallFailure::Usage("could not resolve the working directory".to_owned())
    })?;
    let cache_root = package_cache_dir().map_err(vaeljs_npm::InstallFailure::Runtime)?;
    let built = build_clients(&cwd, args.offline).map_err(vaeljs_npm::InstallFailure::Runtime)?;
    vaeljs_npm::add_packages_with_clients_and_policy(
        &vaeljs_npm::AddOptions {
            auto_install_peers: args.auto_install_peers,
            cwd,
            config: match &args.config {
                ConfigChoice::Explicit(path) => Some(path.clone()),
                ConfigChoice::Auto | ConfigChoice::Disabled => None,
            },
            name: args.name.clone(),
            package_name: args.package_name.clone(),
            dev: args.dev,
            offline: args.offline,
            specifiers: args.specifiers.clone(),
            cache_root,
        },
        Some(built.npm.as_ref()),
        built
            .jsr
            .as_ref()
            .map(|jsr| jsr as &dyn vaeljs_npm::JsrRegistry),
        built.github.as_ref(),
        &args.policy,
    )
}

#[cfg(feature = "npm")]
fn execute_install(
    args: &InstallArgs,
) -> Result<vaeljs_npm::InstallReport, vaeljs_npm::InstallFailure> {
    let cwd = std::env::current_dir().map_err(|_| {
        vaeljs_npm::InstallFailure::Usage("could not resolve the working directory".to_owned())
    })?;
    let cache_root = package_cache_dir().map_err(vaeljs_npm::InstallFailure::Runtime)?;
    let offline = args.offline || args.frozen_lockfile;
    let built = build_clients(&cwd, offline).map_err(vaeljs_npm::InstallFailure::Runtime)?;
    vaeljs_npm::install_project_with_clients_and_policy(
        &vaeljs_npm::InstallOptions {
            auto_install_peers: args.auto_install_peers,
            cwd,
            config: match &args.config {
                ConfigChoice::Explicit(path) => Some(path.clone()),
                ConfigChoice::Auto | ConfigChoice::Disabled => None,
            },
            frozen_lockfile: args.frozen_lockfile,
            offline: args.offline,
            cache_root,
        },
        Some(built.npm.as_ref()),
        built
            .jsr
            .as_ref()
            .map(|jsr| jsr as &dyn vaeljs_npm::JsrRegistry),
        built.github.as_ref(),
        &args.policy,
    )
}

#[cfg(feature = "npm")]
fn package_cache_dir() -> Result<PathBuf, String> {
    if let Some(cache_home) = std::env::var_os("XDG_CACHE_HOME") {
        let path = PathBuf::from(&cache_home);
        if path.is_absolute() {
            return Ok(path.join("vaeljs").join("packages"));
        }
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .ok_or_else(|| {
            "no CAS cache directory is configured; set XDG_CACHE_HOME or HOME".to_owned()
        })?;
    Ok(PathBuf::from(home)
        .join(".cache")
        .join("vaeljs")
        .join("packages"))
}

#[cfg(feature = "npm")]
struct BuiltClients {
    npm: Box<dyn vaeljs_npm::NpmRegistry>,
    jsr: Option<vaeljs_npm::RemoteJsrRegistry>,
    github: Option<vaeljs_npm::RemoteGithubClient>,
}

#[cfg(feature = "npm")]
fn build_clients(project_dir: &std::path::Path, offline: bool) -> Result<BuiltClients, String> {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let npmrc = vaeljs_npm::NpmrcConfig::load_for_project(project_dir, home.as_deref(), &|name| {
        std::env::var(name).ok()
    })
    .map_err(|err| err.to_string())?;
    if offline {
        return Ok(BuiltClients {
            npm: Box::new(vaeljs_npm::OfflineNpmRegistry::new(npmrc)),
            jsr: None,
            github: None,
        });
    }
    let origin = npmrc.default_registry_origin().to_owned();
    let client = vaeljs_remote::RemoteClient::new(vaeljs_remote::RemoteOptions::new());
    let jsr = vaeljs_npm::RemoteJsrRegistry::with_client(&client);
    let github = vaeljs_npm::RemoteGithubClient::with_client(&client);
    let npm = Box::new(vaeljs_npm::RemoteNpmRegistry::with_client_and_npmrc(
        origin, client, npmrc, false,
    ));
    Ok(BuiltClients {
        npm,
        jsr: Some(jsr),
        github: Some(github),
    })
}
