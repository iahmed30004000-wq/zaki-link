//! zakilink-helper command line:
//!
//! The MODE is always the FIRST argument (nothing later in the command line can select another mode);
//! options follow. Values that come from outside (a client image path, the nonce) are passed as ONE
//! token `--name=value`, so no value can ever be read as a flag.
//!
//!   --service [--name N]                      run as the Windows service (started by the SCM only)
//!   --session-helper --user-sid S-1-5-... [--pipe NAME] [--sas-pipe NAME] [--stop-event NAME]
//!                    [--expires-secs N] [--client-image=PATH] [--nonce=HEX]
//!                                             the session agent (spawned by the service, as SYSTEM,
//!                                             only while an administrator has armed it)
//!   --dev-agent --pipe NAME [--no-inject] [--force-secure] [--sas-pipe NAME]
//!                                             run the agent as the CURRENT user (current-user-only
//!                                             pipe ACL): for development and tests; grants nothing
//!                                             beyond the user's own rights
//!   --install-service [--name N] [--unattended] [--enable-sas-policy] [--dry-run] [--expect-sha256=HEX]   (elevated, opt-in)
//!   --uninstall-service [--name N] [--dry-run]                                       (elevated)
//!   --arm <minutes> [--client-image=PATH] [--nonce=HEX]   (elevated: the UAC prompt is the consent) arm the service
//!   --disarm                                  (elevated) disarm the service now
//!   --status                                  print one JSON line (no elevation needed)
//!
//! Exit codes of --arm / --disarm: 0 ok, 2 usage, 3 service not reachable (not installed / not
//! running / not elevated), 4 refused by the service.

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
    use std::sync::Arc;
    use std::time::Duration;
    use zakilink_helper::agent::{self, ServeEnd, ServerCfg};
    use zakilink_helper::inject::Counters;
    use zakilink_helper::shared::client;
    use zakilink_helper::shared::ctl::{clamp_minutes, CtlReq};
    use zakilink_helper::shared::proto;
    use zakilink_helper::{gdi, install, winutil, DEFAULT_PIPE, DEFAULT_SERVICE, EXIT_CLIENT_LEFT, EXIT_EXPIRED, EXIT_NO_PIPE, EXIT_STOPPED, VERSION};
    use zakilink_helper::service;

    let args: Vec<String> = std::env::args().skip(1).collect();
    // the mode is args[0] and nothing else; everything after it is an option of that mode
    let mode = args.first().map(|s| s.as_str()).unwrap_or("");
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    let has = |f: &str| rest.iter().any(|a| a == f);
    let kv = |prefix: &str| rest.iter().find_map(|a| a.strip_prefix(prefix)).map(String::from);
    let name = arg_value(rest, "--name").unwrap_or_else(|| DEFAULT_SERVICE.to_string());
    let pipe = arg_value(rest, "--pipe").unwrap_or_else(|| DEFAULT_PIPE.to_string());
    let sas_pipe = arg_value(rest, "--sas-pipe").unwrap_or_else(|| format!("{DEFAULT_SERVICE}-svc"));

    if mode == "--version" {
        println!("zakilink-helper {VERSION}");
        return 0;
    }

    if mode == "--service" {
        return match service::run_dispatcher(&name) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("service dispatcher failed: {e}");
                1
            }
        };
    }

    if mode == "--status" {
        println!("{}", serde_json::to_string(&install::status(&name)).unwrap_or_else(|_| "{}".into()));
        return 0;
    }

    if mode == "--arm" || mode == "--disarm" {
        if !install::valid_service_name(&name) {
            eprintln!("bad service name");
            return 2;
        }
        let req = if mode == "--arm" {
            let Some(m) = rest.first().and_then(|v| v.parse::<u32>().ok()).filter(|m| *m > 0) else {
                eprintln!("usage: --arm <minutes 1-480> [--client-image=PATH] [--nonce=HEX]");
                return 2;
            };
            let (image, nonce) = (kv("--client-image="), kv("--nonce="));
            if image.as_deref().map(|i| !zakilink_helper::arm::image_ok(i)).unwrap_or(false) || nonce.as_deref().map(|n| !zakilink_helper::arm::nonce_ok(n)).unwrap_or(false) {
                eprintln!("bad --client-image (must be an absolute path) or --nonce (hex)");
                return 2;
            }
            CtlReq::Arm { minutes: clamp_minutes(m), image, nonce }
        } else {
            CtlReq::Disarm
        };
        // the service must be the installed exe (a squatter pipe must not get the request)
        let server = install::installed_exe();
        return match client::ctl_request(&format!("{name}-ctl"), &req, Duration::from_secs(8), Some(&server)) {
            Ok(r) if r.ok => {
                println!("{}", serde_json::to_string(&r).unwrap_or_default());
                0
            }
            Ok(r) => {
                eprintln!("refused: {}", r.err.unwrap_or_default());
                4
            }
            Err(e) => {
                eprintln!("service not reachable: {e}");
                3
            }
        };
    }

    if mode == "--install-service" {
        let opts = install::InstallOpts {
            name,
            enable_sas_policy: has("--enable-sas-policy"),
            unattended: has("--unattended"),
            dry_run: has("--dry-run"),
            expect_sha256: kv("--expect-sha256="),
            with_net: has("--with-net"),
        };
        return match install::install(&opts) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("install failed: {e}");
                1
            }
        };
    }
    if mode == "--prelogin-set" {
        let Some(h) = kv("--handoff=") else {
            eprintln!("usage: --prelogin-set \"--handoff=<path>\" [--name N]");
            return 2;
        };
        return match install::prelogin_set(&name, &h) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("prelogin-set failed: {e}");
                1
            }
        };
    }
    if mode == "--prelogin-clear" {
        return match install::prelogin_clear(&name) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("prelogin-clear failed: {e}");
                1
            }
        };
    }
    if mode == "--uninstall-service" {
        return match install::uninstall(&name, has("--dry-run")) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("uninstall failed: {e}");
                1
            }
        };
    }

    let agent_mode = mode == "--session-helper" || mode == "--dev-agent";
    if agent_mode {
        gdi::set_dpi_aware();
        let dev = mode == "--dev-agent";
        let bridge = !dev && has("--bridge");
        let service_pid = arg_value(rest, "--service-pid").and_then(|v| v.parse::<u32>().ok()).filter(|p| *p != 0);
        if bridge && service_pid.is_none() {
            eprintln!("--bridge needs --service-pid");
            return 1;
        }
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
        } else if bridge {
            // the bridge agent (8-3d): no user (nobody may be signed in), served on a SYSTEM-only pipe to the service process alone
            (zakilink_helper::shared::proto::SERVICE_PIPE_SDDL.to_string(), true, false, false)
        } else {
            let Some(sid) = arg_value(rest, "--user-sid") else {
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
        let expires = arg_value(rest, "--expires-secs").and_then(|v| v.parse::<u64>().ok()).map(Duration::from_secs);
        // service mode must have an arming window: an agent without one is never started by the service
        if !dev && expires.is_none() {
            eprintln!("--session-helper needs --expires-secs");
            return 1;
        }
        let client_image = kv("--client-image=");
        let nonce = kv("--nonce=");
        if client_image.as_deref().map(|i| !zakilink_helper::arm::image_ok(i)).unwrap_or(false) || nonce.as_deref().map(|n| !zakilink_helper::arm::nonce_ok(n)).unwrap_or(false) {
            eprintln!("bad --client-image or --nonce");
            return 1;
        }
        let stop = Arc::new(winutil::StopSignal::new());
        if let Some(ev) = arg_value(rest, "--stop-event") {
            // the service signals this event to disarm: wake up (no polling) and leave
            match winutil::open_event_for_wait(&ev) {
                Ok(h) => {
                    let st = stop.clone();
                    std::thread::Builder::new()
                        .name("zakilink-stop".into())
                        .spawn(move || unsafe {
                            use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
                            WaitForSingleObject(h.0, INFINITE);
                            st.set();
                            drop(h);
                        })
                        .ok();
                }
                Err(e) => {
                    eprintln!("cannot open the stop event: {e}");
                    return 1;
                }
            }
        }
        let cfg = ServerCfg {
            pipe_name: pipe,
            sddl,
            inject,
            force_secure: force,
            sas_pipe,
            server_exe: if dev { None } else { std::env::current_exe().ok() },
            one_shot: !dev,
            verify_client: !dev,
            client_image,
            client_pid: if bridge { service_pid } else { None },
            nonce,
            first_client_within: if dev { None } else { Some(Duration::from_secs(20)) },
            expires,
            log_events: log,
            counters: Arc::new(Counters::default()),
        };
        // the exit code tells the service why we left: a client that left or a lapsed window disarms it;
        // a nonzero "pipe" code makes it back off (e.g. the pipe name is already taken)
        return match agent::serve_ext(&cfg, &stop) {
            Ok(ServeEnd::Stopped) => EXIT_STOPPED as i32,
            Ok(ServeEnd::ClientLeft) | Ok(ServeEnd::NoClient) => EXIT_CLIENT_LEFT as i32,
            Ok(ServeEnd::Expired) => EXIT_EXPIRED as i32,
            Err(e) => {
                eprintln!("cannot create the pipe: {e}");
                EXIT_NO_PIPE as i32
            }
        };
    }

    eprintln!(
        "zakilink-helper {VERSION}\nusage: --install-service [--name N] [--unattended] [--enable-sas-policy] [--dry-run] | --uninstall-service [--name N] | --arm <minutes> | --disarm | --status | --version"
    );
    2
}
