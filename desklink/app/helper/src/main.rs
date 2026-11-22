//! zakilink-helper command line:
//!
//!   --service [--name N]                      run as the Windows service (started by the SCM only)
//!   --session-helper --user-sid S-1-5-... [--pipe NAME] [--sas-pipe NAME]
//!                                             the session agent (spawned by the service as SYSTEM)
//!   --dev-agent --pipe NAME [--no-inject] [--force-secure] [--sas-pipe NAME]
//!                                             run the agent as the CURRENT user (current-user-only
//!                                             pipe ACL): for development and tests; grants nothing
//!                                             beyond the user's own rights
//!   --install-service [--name N] [--enable-sas-policy] [--dry-run]     (elevated, opt-in)
//!   --uninstall-service [--name N] [--dry-run]                         (elevated)

#[cfg(windows)]
fn main() {
    std::process::exit(real_main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("zakilink-helper only runs on Windows");
    std::process::exit(2);
}

#[cfg(windows)]
fn arg_value(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned()
}

#[cfg(windows)]
fn real_main() -> i32 {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use zakilink_helper::agent::{self, ServerCfg};
    use zakilink_helper::inject::Counters;
    use zakilink_helper::shared::proto;
    use zakilink_helper::{gdi, install, sas, service, winutil, DEFAULT_PIPE, DEFAULT_SERVICE, VERSION};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let name = arg_value(&args, "--name").unwrap_or_else(|| DEFAULT_SERVICE.to_string());
    let pipe = arg_value(&args, "--pipe").unwrap_or_else(|| DEFAULT_PIPE.to_string());
    let sas_pipe = arg_value(&args, "--sas-pipe").unwrap_or_else(|| format!("{DEFAULT_SERVICE}-svc"));

    if has("--version") {
        println!("zakilink-helper {VERSION}");
        return 0;
    }

    if has("--service") {
        return match service::run_dispatcher(&name) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("service dispatcher failed: {e}");
                1
            }
        };
    }

    if has("--install-service") {
        let opts = install::InstallOpts { name, enable_sas_policy: has("--enable-sas-policy"), dry_run: has("--dry-run") };
        return match install::install(&opts) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("install failed: {e}");
                1
            }
        };
    }
    if has("--uninstall-service") {
        return match install::uninstall(&name, has("--dry-run")) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("uninstall failed: {e}");
                1
            }
        };
    }

    let agent_mode = has("--session-helper") || has("--dev-agent");
    if agent_mode {
        gdi::set_dpi_aware();
        let dev = has("--dev-agent");
        let (sddl, inject, force, log) = if dev {
            let sid = match winutil::current_user_sid() {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("cannot resolve the current user: {e}");
                    return 1;
                }
            };
            match agent::dev_sddl(&sid) {
                Ok(s) => (s, !has("--no-inject"), has("--force-secure"), true),
                Err(e) => {
                    eprintln!("{e}");
                    return 1;
                }
            }
        } else {
            let Some(sid) = arg_value(&args, "--user-sid") else {
                eprintln!("--session-helper needs --user-sid");
                return 1;
            };
            match proto::pipe_sddl(&sid) {
                Ok(s) => (s, true, false, false),
                Err(_) => {
                    eprintln!("invalid --user-sid");
                    return 1;
                }
            }
        };
        let cfg = ServerCfg {
            pipe_name: pipe,
            sddl,
            inject,
            force_secure: force,
            sas_pipe,
            sas_ready: sas::sas_ready(),
            log_events: log,
            counters: Arc::new(Counters::default()),
        };
        let stop = AtomicBool::new(false);
        // a nonzero exit makes the service back off (e.g. the pipe name is already taken)
        return match agent::serve(&cfg, &stop) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("cannot create the pipe: {e}");
                3
            }
        };
    }

    eprintln!("zakilink-helper {VERSION}\nusage: --install-service [--name N] [--enable-sas-policy] [--dry-run] | --uninstall-service [--name N] | --version");
    2
}
