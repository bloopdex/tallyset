//! `tallyset`: run the server, administer a data directory, and drive the control plane.
//!
//! Exit codes: 0 success, 1 error (including an unreachable server), 2 usage, 3 invalid document or
//! input, 4 conflict (someone else changed it, or nothing to change), 5 not authenticated, not
//! permitted or not found.

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::io::{BufRead, IsTerminal};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use tallyset_core::document::Format;

mod doctor;

#[derive(Parser)]
#[command(name = "tallyset", version, about = "Typed runtime configuration with per-instance adoption tracking")]
struct Cli {
    /// Output format.
    #[arg(long, short = 'o', global = true, value_enum, default_value_t = Output::Text)]
    output: Output,
    /// Server URL, for client commands.
    #[arg(long, global = true, env = "TALLYSET_SERVER")]
    server: Option<String>,
    /// API token (`tsp_…`), for client commands.
    #[arg(long, global = true, env = "TALLYSET_TOKEN", hide_env_values = true)]
    token: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
enum Output {
    Text,
    Json,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the server.
    Serve(ServeArgs),
    /// Offline administration of a data directory (the server may be running).
    Admin {
        #[command(subcommand)]
        cmd: AdminCmd,
    },
    /// Sign in with a password and print a new API token.
    Login {
        #[arg(long, short)]
        username: String,
        /// Token name.
        #[arg(long, default_value = "cli")]
        name: String,
    },
    /// Projects and their members.
    Project {
        #[command(subcommand)]
        cmd: ProjectCmd,
    },
    /// Applications.
    App {
        #[command(subcommand)]
        cmd: AppCmd,
    },
    /// Environments.
    Env {
        #[command(subcommand)]
        cmd: EnvCmd,
    },
    /// Configuration schemas.
    Schema {
        #[command(subcommand)]
        cmd: SchemaCmd,
    },
    /// Configuration documents and versions.
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
    /// Progressive rollouts: a new version to a growing share of instances.
    Rollout {
        #[command(subcommand)]
        cmd: RolloutCmd,
    },
    /// Consumers (running instances) and their adoption of the current version.
    Consumers {
        #[command(flatten)]
        t: EnvTarget,
        /// Only consumers in this state for the current version (or `stale`).
        #[arg(long)]
        state: Option<String>,
    },
    /// Adoption of the current version in every environment of an application.
    Status {
        #[command(flatten)]
        t: AppTarget,
    },
    /// API and consumer tokens.
    Token {
        #[command(subcommand)]
        cmd: TokenCmd,
    },
    /// Users (administrators only).
    User {
        #[command(subcommand)]
        cmd: UserCmd,
    },
    /// Check the server, the token, an application's fleet and a data directory; say what to fix.
    Doctor {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: Option<String>,
        #[arg(long, short, env = "TALLYSET_APP")]
        app: Option<String>,
        /// A data directory to check on this machine (read-only; safe while the server runs).
        #[arg(long, env = "TALLYSET_DATA")]
        data: Option<PathBuf>,
    },
    /// The audit log of a project (or of everything, for administrators).
    Audit {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: u32,
        /// Print every event, oldest first, as JSON Lines (one object per line) for archiving or a SIEM.
        #[arg(long)]
        export: bool,
        /// With --export: only events after this id (the last one a previous export printed).
        #[arg(long, requires = "export")]
        after: Option<i64>,
    },
}

#[derive(Args)]
struct ServeArgs {
    /// Data directory (created if missing).
    #[arg(long, env = "TALLYSET_DATA", default_value = "tallyset-data")]
    data: PathBuf,
    #[arg(long, env = "TALLYSET_LISTEN", default_value = "127.0.0.1:8470")]
    listen: SocketAddr,
    #[arg(long, env = "TALLYSET_TLS_CERT")]
    tls_cert: Option<PathBuf>,
    #[arg(long, env = "TALLYSET_TLS_KEY")]
    tls_key: Option<PathBuf>,
    /// Directory of the built dashboard (web/dist).
    #[arg(long, env = "TALLYSET_WEB")]
    web: Option<PathBuf>,
    /// Serve plain HTTP on a non-loopback address (only behind a TLS-terminating proxy).
    #[arg(long)]
    allow_plaintext: bool,
    /// Seconds of silence after which a consumer counts as stale.
    #[arg(long, default_value_t = 150)]
    stale_after: u64,
    /// Requests per minute per client address (0 = unlimited).
    #[arg(long, default_value_t = 6000)]
    rate_limit: u32,
    /// Address of a reverse proxy whose X-Forwarded-For header names the client, for rate limits and
    /// logs (repeatable; comma-separated in the environment variable).
    #[arg(long, env = "TALLYSET_TRUSTED_PROXY", value_delimiter = ',')]
    trusted_proxy: Vec<std::net::IpAddr>,
    /// Live instances allowed per application environment; registering more is refused.
    #[arg(long, default_value_t = 10_000)]
    max_instances: u32,
}

#[derive(Subcommand)]
enum AdminCmd {
    /// Create the first administrator, or recover access by resetting an administrator's password.
    /// The password is read from TALLYSET_PASSWORD or the first line of standard input.
    Bootstrap {
        #[arg(long, env = "TALLYSET_DATA", default_value = "tallyset-data")]
        data: PathBuf,
        #[arg(long, default_value = "admin")]
        username: String,
    },
    /// Issue an API token for a user.
    Token {
        #[arg(long, env = "TALLYSET_DATA", default_value = "tallyset-data")]
        data: PathBuf,
        #[arg(long)]
        username: String,
        #[arg(long, default_value = "admin")]
        name: String,
    },
    /// Write a consistent copy of the database (safe while the server runs), and verify it.
    Backup {
        #[arg(long, env = "TALLYSET_DATA", default_value = "tallyset-data")]
        data: PathBuf,
        #[arg(long)]
        to: PathBuf,
    },
    /// Replace the database with a backup, after verifying it. Stop the server first; the current
    /// database is kept beside it.
    Restore {
        #[arg(long, env = "TALLYSET_DATA", default_value = "tallyset-data")]
        data: PathBuf,
        #[arg(long)]
        from: PathBuf,
    },
    /// Prune adoption history older than N days, and instances not seen since, through the server (an
    /// administrator's token). Versions, schemas, rollouts and the audit log are never pruned.
    Prune {
        #[arg(long)]
        older_than_days: u32,
        /// Count what would go; change nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Args)]
struct AppTarget {
    #[arg(long, short, env = "TALLYSET_PROJECT")]
    project: String,
    #[arg(long, short, env = "TALLYSET_APP")]
    app: String,
}

#[derive(Args)]
struct EnvTarget {
    #[command(flatten)]
    a: AppTarget,
    #[arg(long, short, env = "TALLYSET_ENV")]
    env: String,
}

impl AppTarget {
    fn path(&self) -> String {
        format!("/api/v1/projects/{}/apps/{}", self.project, self.app)
    }
}

impl EnvTarget {
    fn path(&self) -> String {
        format!("{}/envs/{}", self.a.path(), self.env)
    }
}

#[derive(Subcommand)]
enum ProjectCmd {
    Create {
        slug: String,
        #[arg(long)]
        name: Option<String>,
        /// Comma-separated environments, in promotion order (default: development,testing,staging,production).
        #[arg(long, value_delimiter = ',')]
        envs: Option<Vec<String>>,
    },
    List,
    Show {
        slug: String,
    },
    /// Give a user a role: viewer, maintainer, approver or owner.
    Grant {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: String,
        username: String,
        role: String,
    },
    Revoke {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: String,
        username: String,
    },
}

#[derive(Subcommand)]
enum AppCmd {
    Create {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: String,
        slug: String,
        #[arg(long)]
        name: Option<String>,
    },
}

#[derive(Subcommand)]
enum EnvCmd {
    Create {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: String,
        slug: String,
        /// Publishing needs the approver role.
        #[arg(long)]
        protected: bool,
    },
}

#[derive(Subcommand)]
enum SchemaCmd {
    /// Push a new schema version (JSON Schema 2020-12, as JSON or YAML).
    Push {
        #[command(flatten)]
        t: AppTarget,
        file: PathBuf,
        #[arg(long, short)]
        message: String,
    },
    /// What pushing a schema would mean: changes from the latest version, and whether each
    /// environment's current document still satisfies it. Pushes nothing.
    Check {
        #[command(flatten)]
        t: AppTarget,
        file: PathBuf,
        /// Exit 3 when the verdict is at least this, or a current document would be invalid.
        #[arg(long, value_enum)]
        fail_on: Option<FailOn>,
    },
    List {
        #[command(flatten)]
        t: AppTarget,
    },
}

#[derive(Subcommand)]
enum RolloutCmd {
    /// Start rolling out a new version (needs a published version to start from).
    Start {
        #[command(flatten)]
        t: EnvTarget,
        file: PathBuf,
        #[arg(long, short)]
        message: String,
        /// Percentages, rising, ending at 100.
        #[arg(long, value_delimiter = ',', default_value = "5,25,50,100")]
        steps: Vec<u32>,
        /// Least time per step before it advances by itself: 90s, 10m, 1h.
        #[arg(long, default_value = "5m", value_parser = parse_duration)]
        hold: u64,
        /// Rejected or failed share of a step's instances that stops the rollout: 0.05 or 5%.
        #[arg(long, default_value = "5%", value_parser = parse_ratio)]
        max_failure: f64,
        /// Confirmations a step needs before it advances by itself.
        #[arg(long, default_value_t = 1)]
        min_confirmed: u32,
        #[arg(long, value_enum, default_value_t = OnFailureArg::Rollback)]
        on_failure: OnFailureArg,
        /// Only instances with this label take part (repeat for several): region=eu.
        #[arg(long = "select", value_parser = parse_label)]
        select: Vec<(String, String)>,
        /// Start later (RFC 3339).
        #[arg(long)]
        start_at: Option<String>,
        #[arg(long)]
        expect_seq: Option<i64>,
        #[arg(long)]
        schema_version: Option<i64>,
        #[arg(long)]
        force: bool,
    },
    /// Rollouts of an environment, newest first.
    List {
        #[command(flatten)]
        t: EnvTarget,
    },
    /// One rollout (the newest if no id), with its history.
    Status {
        #[command(flatten)]
        t: EnvTarget,
        id: Option<i64>,
        /// Wait until it completes (exit 0) or stops: aborted, rolled back or paused (exit 1).
        #[arg(long)]
        wait: bool,
    },
    /// Approve a rollout someone else started (protected environments).
    Approve(RolloutRef),
    /// Stop where it is; instances keep what they were told.
    Pause(RolloutRef),
    /// Continue a paused rollout; its step's hold starts again.
    Resume(RolloutRef),
    /// Move to the next step now (or complete at the last); a paused rollout also resumes.
    Advance(RolloutRef),
    /// End it; everyone returns to the version it started from.
    Abort(RolloutRef),
}

#[derive(Args)]
struct RolloutRef {
    #[command(flatten)]
    t: EnvTarget,
    id: i64,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum OnFailureArg {
    Rollback,
    Pause,
}

fn parse_duration(s: &str) -> Result<u64, String> {
    let (n, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let n: u64 = n.parse().map_err(|_| format!("`{s}`: a number with s, m or h, like 90s or 10m"))?;
    match unit {
        "" | "s" => Ok(n),
        "m" => Ok(n * 60),
        "h" => Ok(n * 3600),
        _ => Err(format!("`{s}`: the unit is s, m or h")),
    }
}

fn parse_ratio(s: &str) -> Result<f64, String> {
    let r = match s.strip_suffix('%') {
        Some(p) => p.parse::<f64>().map(|p| p / 100.0),
        None => s.parse::<f64>(),
    }
    .map_err(|_| format!("`{s}`: a ratio like 0.05 or a percentage like 5%"))?;
    if (0.0..=1.0).contains(&r) { Ok(r) } else { Err(format!("`{s}`: between 0 and 100%")) }
}

fn parse_label(s: &str) -> Result<(String, String), String> {
    s.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())).ok_or_else(|| format!("`{s}`: key=value"))
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum FailOn {
    Review,
    Breaking,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Validate a document against the latest (or a given) schema version.
    Validate {
        #[command(flatten)]
        t: AppTarget,
        file: PathBuf,
        #[arg(long)]
        schema_version: Option<i64>,
        /// Also check against the schema versions this environment's running consumers declared.
        #[arg(long, short, env = "TALLYSET_ENV")]
        env: Option<String>,
    },
    /// Publish a document as the new version of an environment.
    Publish {
        #[command(flatten)]
        t: EnvTarget,
        file: PathBuf,
        #[arg(long, short)]
        message: String,
        /// Fail unless the environment is still at this version (0 = no version yet).
        #[arg(long)]
        expect_seq: Option<i64>,
        #[arg(long)]
        schema_version: Option<i64>,
        /// Publish even if running consumers declared a schema version the document does not satisfy.
        #[arg(long)]
        force: bool,
    },
    /// Publish another environment's current configuration here; fields scoped to one environment
    /// keep this environment's values.
    Promote {
        #[command(flatten)]
        t: EnvTarget,
        /// The environment to promote from.
        #[arg(long)]
        from: String,
        #[arg(long, short, required_unless_present = "dry_run")]
        message: Option<String>,
        #[arg(long)]
        expect_seq: Option<i64>,
        /// Fail unless the source environment is still at this version (the one a --dry-run showed).
        #[arg(long)]
        from_seq: Option<i64>,
        #[arg(long)]
        force: bool,
        /// Show what would be published, and publish nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Version history of an environment.
    Versions {
        #[command(flatten)]
        t: EnvTarget,
        #[arg(long, default_value_t = 20)]
        limit: u32,
    },
    /// Print a version's document (default: the current one).
    Show {
        #[command(flatten)]
        t: EnvTarget,
        seq: Option<i64>,
    },
    /// Differences between two versions of an environment (default: current and previous).
    Diff {
        #[command(flatten)]
        t: EnvTarget,
        #[arg(long)]
        from: Option<i64>,
        #[arg(long)]
        to: Option<i64>,
    },
    /// Differences between the current versions of two environments.
    Compare {
        #[command(flatten)]
        t: AppTarget,
        from_env: String,
        to_env: String,
    },
    /// Publish an earlier version's content again, as a new version.
    Rollback {
        #[command(flatten)]
        t: EnvTarget,
        #[arg(long)]
        to: i64,
        #[arg(long, short)]
        message: String,
        #[arg(long)]
        expect_seq: Option<i64>,
    },
}

#[derive(Subcommand)]
enum TokenCmd {
    /// Create an API token for yourself.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long)]
        expires_in_days: Option<i64>,
    },
    /// List your API tokens.
    List,
    /// Create a consumer token, for the instances of an application in one environment.
    Consumer {
        #[command(flatten)]
        t: EnvTarget,
        #[arg(long)]
        name: String,
        #[arg(long)]
        expires_in_days: Option<i64>,
    },
    /// Revoke one of your API tokens.
    Revoke { id: i64 },
    /// Revoke a consumer token.
    RevokeConsumer {
        #[arg(long, short, env = "TALLYSET_PROJECT")]
        project: String,
        id: i64,
    },
}

#[derive(Subcommand)]
enum UserCmd {
    /// Create a user; the password is read from TALLYSET_PASSWORD or standard input.
    Create {
        username: String,
        #[arg(long)]
        admin: bool,
    },
    List,
    Disable {
        username: String,
    },
    Enable {
        username: String,
    },
}

struct Fail(u8, String);

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail(1, s)
    }
}

type R<T> = Result<T, Fail>;

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Fail(code, msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(code)
        }
    }
}

fn read_password() -> R<String> {
    if let Ok(p) = std::env::var("TALLYSET_PASSWORD") {
        return Ok(p);
    }
    if std::io::stdin().is_terminal() {
        eprint!("password (input is visible; prefer TALLYSET_PASSWORD or a pipe): ");
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| Fail(1, e.to_string()))?;
    Ok(line.trim_end_matches(['\r', '\n']).to_string())
}

fn run(cli: Cli) -> R<()> {
    let out = cli.output;
    let client = || Client::new(cli.server.clone(), cli.token.clone());
    match cli.cmd {
        Cmd::Serve(a) => {
            tallyset_server::init_logging();
            let opts = tallyset_server::ServeOptions {
                data_dir: a.data,
                listen: a.listen,
                tls_cert: a.tls_cert,
                tls_key: a.tls_key,
                web_dir: a.web,
                allow_plaintext: a.allow_plaintext,
                settings: tallyset_server::Settings {
                    stale_after: Duration::from_secs(a.stale_after),
                    rate_limit_per_minute: a.rate_limit,
                    trusted_proxies: a.trusted_proxy,
                    max_instances: a.max_instances,
                    ..tallyset_server::Settings::default()
                },
            };
            let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
            rt.block_on(tallyset_server::serve(opts))?;
        }
        Cmd::Admin { cmd } => match cmd {
            AdminCmd::Bootstrap { data, username } => {
                let password = read_password()?;
                let db = tallyset_server::Db::open(&data).map_err(|e| e.to_string())?;
                let created = tallyset_server::admin::bootstrap(&db, &username, &password).map_err(|e| Fail(3, e))?;
                say(out, json!({"username": username, "created": created}), || {
                    if created {
                        format!("created administrator `{username}`")
                    } else {
                        format!("reset `{username}` and made it an administrator; its sessions ended")
                    }
                });
            }
            AdminCmd::Token { data, username, name } => {
                let db = tallyset_server::Db::open(&data).map_err(|e| e.to_string())?;
                let token = tallyset_server::admin::issue_token(&db, &username, &name).map_err(|e| Fail(5, e))?;
                print_token(out, &token);
            }
            AdminCmd::Backup { data, to } => {
                let db = tallyset_server::Db::open(&data).map_err(|e| e.to_string())?;
                let sum = db.backup_to(&to).map_err(|e| e.to_string())?;
                say(out, json!({"backup": to, "verified": true, "projects": sum.projects, "versions": sum.versions}), || {
                    format!("wrote and verified {} ({} projects, {} versions)", to.display(), sum.projects, sum.versions)
                });
            }
            AdminCmd::Restore { data, from } => {
                let (sum, aside) = tallyset_server::db::restore(&data, &from).map_err(|e| Fail(1, e.to_string()))?;
                say(out, json!({"restored": from, "previous": aside, "projects": sum.projects, "versions": sum.versions}), || {
                    let kept = aside.map(|a| format!("; the previous database is {}", a.display())).unwrap_or_default();
                    format!("restored {} ({} projects, {} versions){kept}", from.display(), sum.projects, sum.versions)
                });
            }
            AdminCmd::Prune { older_than_days, dry_run } => {
                let v =
                    client()?.send("POST", "/api/v1/admin/prune", Some(json!({"older_than_days": older_than_days, "dry_run": dry_run})))?;
                show(out, &v, |v| {
                    let verb = if dry_run { "would remove" } else { "removed" };
                    format!(
                        "{verb} {} adoption events from before {}, {} instances not seen since, and {} expired sessions",
                        v["adoption_events"],
                        s(&v["cutoff"]),
                        v["consumers"],
                        v["expired_sessions"]
                    )
                });
            }
        },
        Cmd::Login { username, name } => {
            let c = client()?;
            let password = read_password()?;
            let token = c.login(&username, &password, &name)?;
            print_token(out, &token);
        }
        Cmd::Project { cmd } => {
            let c = client()?;
            match cmd {
                ProjectCmd::Create { slug, name, envs } => {
                    let mut body = json!({"slug": slug, "name": name});
                    if let Some(e) = envs {
                        body["environments"] = json!(e);
                    }
                    c.send("POST", "/api/v1/projects", Some(body))?;
                    say(out, json!({"created": slug}), || format!("created project `{slug}`"));
                }
                ProjectCmd::List => {
                    let v = c.send("GET", "/api/v1/projects", None)?;
                    show(out, &v, |v| table(&v["projects"], &[("PROJECT", "slug"), ("NAME", "name"), ("ROLE", "role")]));
                }
                ProjectCmd::Show { slug } => {
                    let v = c.send("GET", &format!("/api/v1/projects/{slug}"), None)?;
                    show(out, &v, |v| {
                        let envs: Vec<String> = v["environments"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .map(|e| format!("{}{}", s(&e["slug"]), if e["protected"] == true { " (protected)" } else { "" }))
                            .collect();
                        format!(
                            "project {} — your role: {}\nenvironments: {}\n\n{}",
                            s(&v["slug"]),
                            s(&v["role"]),
                            envs.join(" → "),
                            table(&v["applications"], &[("APPLICATION", "slug"), ("NAME", "name"), ("CREATED", "created_at")])
                        )
                    });
                }
                ProjectCmd::Grant { project, username, role } => {
                    c.send("PUT", &format!("/api/v1/projects/{project}/members/{username}"), Some(json!({"role": role})))?;
                    say(out, json!({"project": project, "username": username, "role": role}), || {
                        format!("{username} is now {role} in {project}")
                    });
                }
                ProjectCmd::Revoke { project, username } => {
                    c.send("DELETE", &format!("/api/v1/projects/{project}/members/{username}"), None)?;
                    say(out, json!({"project": project, "removed": username}), || format!("removed {username} from {project}"));
                }
            }
        }
        Cmd::App { cmd: AppCmd::Create { project, slug, name } } => {
            client()?.send("POST", &format!("/api/v1/projects/{project}/apps"), Some(json!({"slug": slug, "name": name})))?;
            say(out, json!({"created": slug}), || format!("created application `{slug}` in {project}"));
        }
        Cmd::Env { cmd: EnvCmd::Create { project, slug, protected } } => {
            client()?.send("POST", &format!("/api/v1/projects/{project}/envs"), Some(json!({"slug": slug, "protected": protected})))?;
            say(out, json!({"created": slug}), || format!("created environment `{slug}` in {project}"));
        }
        Cmd::Schema { cmd } => {
            let c = client()?;
            match cmd {
                SchemaCmd::Push { t, file, message } => {
                    let doc = read_doc(&file)?;
                    let v = c.send("POST", &format!("{}/schemas", t.path()), Some(json!({"schema": doc, "message": message})))?;
                    show(out, &v, |v| format!("schema version {} ({})\n{}", v["version"], s(&v["hash"]), impact(&v["impact"])));
                }
                SchemaCmd::Check { t, file, fail_on } => {
                    let doc = read_doc(&file)?;
                    let v = c.send("POST", &format!("{}/schemas/check", t.path()), Some(json!({"schema": doc})))?;
                    show(out, &v, |v| match v["compared_to"].as_i64() {
                        Some(n) => format!("compared with schema version {n}\n{}", impact(v)),
                        None => format!("no schema yet\n{}", impact(v)),
                    });
                    let rank = |x: &str| ["compatible", "review", "breaking"].iter().position(|r| *r == x).unwrap_or(2);
                    let invalid = v["environments"].as_array().into_iter().flatten().any(|e| e["valid"] == false);
                    if let Some(f) = fail_on {
                        let limit = match f {
                            FailOn::Review => 1,
                            FailOn::Breaking => 2,
                        };
                        if rank(&s(&v["verdict"])) >= limit || invalid {
                            return Err(Fail(3, format!("the schema change is {}", s(&v["verdict"]))));
                        }
                    }
                }
                SchemaCmd::List { t } => {
                    let v = c.send("GET", &format!("{}/schemas", t.path()), None)?;
                    show(out, &v, |v| {
                        table(
                            &v["schemas"],
                            &[("VERSION", "version"), ("AUTHOR", "author"), ("CREATED", "created_at"), ("MESSAGE", "message")],
                        )
                    });
                }
            }
        }
        Cmd::Config { cmd } => config(out, client()?, cmd)?,
        Cmd::Rollout { cmd } => rollouts(out, client()?, cmd)?,
        Cmd::Consumers { t, state } => {
            let q = state.map(|s| format!("?state={s}")).unwrap_or_default();
            let v = client()?.send("GET", &format!("{}/consumers{q}", t.path()), None)?;
            show(out, &v, |v| {
                let head = v["head_seq"].as_i64().map_or("none".into(), |h| format!("#{h}"));
                format!(
                    "current version: {head}\n{}\n\n{}",
                    summary_line(&v["summary"]),
                    table(
                        &v["consumers"],
                        &[
                            ("INSTANCE", "instance_id"),
                            ("STATE", "head_state"),
                            ("RUNNING", "running_seq"),
                            ("STALE", "stale"),
                            ("LAST SEEN", "last_seen"),
                            ("REASON", "head_reason")
                        ]
                    )
                )
            });
        }
        Cmd::Status { t } => {
            let v = client()?.send("GET", &t.path(), None)?;
            show(out, &v, |v| {
                let mut lines = vec![format!("{}/{} (schema v{})", s(&v["project"]), s(&v["slug"]), s(&v["latest_schema_version"]))];
                for e in v["environments"].as_array().into_iter().flatten() {
                    let head = e["head"]["seq"].as_i64().map_or("—".into(), |h| format!("#{h}"));
                    lines.push(format!("  {:<14} {:<6} {}", s(&e["environment"]), head, summary_line(&e["adoption"])));
                }
                lines.join("\n")
            });
        }
        Cmd::Token { cmd } => {
            let c = client()?;
            match cmd {
                TokenCmd::Create { name, expires_in_days } => {
                    let v = c.send("POST", "/api/v1/tokens", Some(json!({"name": name, "expires_in_days": expires_in_days})))?;
                    print_token(out, s(&v["token"]).as_str());
                }
                TokenCmd::List => {
                    let v = c.send("GET", "/api/v1/tokens", None)?;
                    show(out, &v, |v| token_table(&v["tokens"]));
                }
                TokenCmd::Consumer { t, name, expires_in_days } => {
                    let v =
                        c.send("POST", &format!("{}/tokens", t.path()), Some(json!({"name": name, "expires_in_days": expires_in_days})))?;
                    print_token(out, s(&v["token"]).as_str());
                }
                TokenCmd::Revoke { id } => {
                    c.send("DELETE", &format!("/api/v1/tokens/{id}"), None)?;
                    say(out, json!({"revoked": id}), || format!("revoked token {id}"));
                }
                TokenCmd::RevokeConsumer { project, id } => {
                    c.send("DELETE", &format!("/api/v1/projects/{project}/consumer-tokens/{id}"), None)?;
                    say(out, json!({"revoked": id}), || format!("revoked consumer token {id}"));
                }
            }
        }
        Cmd::User { cmd } => {
            let c = client()?;
            match cmd {
                UserCmd::Create { username, admin } => {
                    let password = read_password()?;
                    c.send("POST", "/api/v1/users", Some(json!({"username": username, "password": password, "is_admin": admin})))?;
                    say(out, json!({"created": username}), || format!("created user `{username}`"));
                }
                UserCmd::List => {
                    let v = c.send("GET", "/api/v1/users", None)?;
                    show(out, &v, |v| {
                        table(
                            &v["users"],
                            &[("USER", "username"), ("ADMIN", "is_admin"), ("DISABLED", "disabled"), ("CREATED", "created_at")],
                        )
                    });
                }
                UserCmd::Disable { username } => {
                    c.send("PATCH", &format!("/api/v1/users/{username}"), Some(json!({"disabled": true})))?;
                    say(out, json!({"disabled": username}), || format!("disabled `{username}`; its sessions and tokens ended"));
                }
                UserCmd::Enable { username } => {
                    c.send("PATCH", &format!("/api/v1/users/{username}"), Some(json!({"disabled": false})))?;
                    say(out, json!({"enabled": username}), || format!("enabled `{username}` (issue new tokens)"));
                }
            }
        }
        Cmd::Doctor { project, app, data } => {
            doctor::run(out, doctor::Target { server: cli.server.clone(), token: cli.token.clone(), project, app, data })?
        }
        Cmd::Audit { project, limit, export, after } => {
            let base = match project {
                Some(p) => format!("/api/v1/projects/{p}/audit"),
                None => "/api/v1/audit".to_string(),
            };
            let c = client()?;
            if export {
                return export_audit(&c, &base, after.unwrap_or(0));
            }
            let v = c.send("GET", &format!("{base}?limit={limit}"), None)?;
            show(out, &v, |v| table(&v["events"], &[("AT", "at"), ("ACTOR", "actor"), ("ACTION", "action"), ("TARGET", "target")]));
        }
    }
    Ok(())
}

/// Page through the audit log oldest first and print each event as one JSON line.
fn export_audit(c: &Client, base: &str, mut after: i64) -> R<()> {
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    loop {
        let v = c.send("GET", &format!("{base}?after={after}&limit=1000"), None)?;
        let events = v["events"].as_array().cloned().unwrap_or_default();
        let Some(last) = events.last().and_then(|e| e["id"].as_i64()) else { return Ok(()) };
        for e in &events {
            // A closed pipe (`| head`) ends the export quietly.
            if writeln!(out, "{e}").is_err() {
                return Ok(());
            }
        }
        after = last;
    }
}

fn rollouts(out: Output, c: Client, cmd: RolloutCmd) -> R<()> {
    match cmd {
        RolloutCmd::Start {
            t,
            file,
            message,
            steps,
            hold,
            max_failure,
            min_confirmed,
            on_failure,
            select,
            start_at,
            expect_seq,
            schema_version,
            force,
        } => {
            let (content, format) = read_raw(&file)?;
            let on_failure = match on_failure {
                OnFailureArg::Rollback => "rollback",
                OnFailureArg::Pause => "pause",
            };
            let selector: serde_json::Map<String, Value> = select.into_iter().map(|(k, v)| (k, Value::String(v))).collect();
            let body = json!({
                "content": content, "format": format, "message": message, "expected_seq": expect_seq,
                "schema_version": schema_version, "force": force, "steps": steps, "hold_seconds": hold,
                "max_failure_ratio": max_failure, "min_confirmed": min_confirmed, "on_failure": on_failure,
                "selector": selector, "start_at": start_at,
            });
            let v = c.send("POST", &format!("{}/rollouts", t.path()), Some(body))?;
            show(out, &v, |v| format!("{}\n{}", rollout_text(v), consumer_checks(&v["consumer_checks"])));
        }
        RolloutCmd::List { t } => {
            let v = c.send("GET", &format!("{}/rollouts", t.path()), None)?;
            show(out, &v, |v| {
                let rows: Vec<String> = v["rollouts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| rollout_text(r).lines().next().unwrap_or_default().to_string())
                    .collect();
                if rows.is_empty() { "no rollouts".into() } else { rows.join("\n") }
            });
        }
        RolloutCmd::Status { t, id, wait } => {
            let id = match id {
                Some(id) => id,
                None => c.send("GET", &format!("{}/rollouts", t.path()), None)?["rollouts"][0]["id"]
                    .as_i64()
                    .ok_or_else(|| Fail(5, format!("no rollouts in {}", t.env)))?,
            };
            let path = format!("{}/rollouts/{id}", t.path());
            let mut v = c.send("GET", &path, None)?;
            while wait && matches!(v["state"].as_str(), Some("pending_approval" | "scheduled" | "running")) {
                std::thread::sleep(std::time::Duration::from_secs(2));
                v = c.send("GET", &path, None)?;
            }
            show(out, &v, |v| {
                let mut text = rollout_text(v);
                for e in v["events"].as_array().into_iter().flatten() {
                    let who = if e["actor"].is_null() { "policy".to_string() } else { s(&e["actor"]) };
                    text.push_str(&format!("\n  {}  {:<16} {:>3}%  {who}", s(&e["at"]), s(&e["action"]), e["percent"]));
                }
                text
            });
            if wait && v["state"] != "completed" {
                return Err(Fail(1, format!("rollout #{id} is {}", s(&v["state"]))));
            }
        }
        RolloutCmd::Approve(r) => rollout_act(out, &c, r, "approve")?,
        RolloutCmd::Pause(r) => rollout_act(out, &c, r, "pause")?,
        RolloutCmd::Resume(r) => rollout_act(out, &c, r, "resume")?,
        RolloutCmd::Advance(r) => rollout_act(out, &c, r, "advance")?,
        RolloutCmd::Abort(r) => rollout_act(out, &c, r, "abort")?,
    }
    Ok(())
}

fn rollout_act(out: Output, c: &Client, r: RolloutRef, action: &str) -> R<()> {
    let v = c.send("POST", &format!("{}/rollouts/{}/{action}", r.t.path(), r.id), Some(json!({})))?;
    show(out, &v, rollout_text);
    Ok(())
}

fn rollout_text(v: &Value) -> String {
    let (seq, steps) = (&v["version"]["seq"], v["steps"].as_array().map_or(0, Vec::len));
    let mut text = format!(
        "rollout #{} {}: step {}/{steps} at {}% (#{seq} from #{})",
        v["id"],
        s(&v["state"]),
        v["step"].as_u64().unwrap_or(0) + 1,
        v["percent"],
        v["baseline"]["seq"],
    );
    let h = &v["health"];
    if h.is_object() {
        text.push_str(&format!(
            "\n  {} of {} eligible instances told #{seq}: {} confirmed, {} rejected or failed ({} active)",
            h["targeted"], h["eligible"], h["confirmed"], h["failed"], h["active"],
        ));
    }
    if let Some(n) = v["next"].as_object() {
        text.push_str(&format!("\n  next: {} (hold: {} s left)", s(&n["decision"]), n["hold_remaining_seconds"]));
    }
    if let Some(r) = v["restored_seq"].as_i64() {
        text.push_str(&format!("\n  everyone returned to the starting content as #{r}"));
    }
    text
}

fn config(out: Output, c: Client, cmd: ConfigCmd) -> R<()> {
    match cmd {
        ConfigCmd::Validate { t, file, schema_version, env } => {
            let (content, format) = read_raw(&file)?;
            let v = c.send(
                "POST",
                &format!("{}/validate", t.path()),
                Some(json!({"content": content, "format": format, "schema_version": schema_version, "environment": env})),
            )?;
            let incompatible = consumers_refusing(&v["consumer_checks"]);
            show(out, &v, |v| {
                let mut text = if v["valid"] == true {
                    format!("valid against schema version {} ({})", v["schema_version"], s(&v["content_hash"]))
                } else {
                    format!("INVALID against schema version {}:\n{}", v["schema_version"], violations(&v["report"]["violations"]))
                };
                if v["report"]["warnings"].as_array().is_some_and(|w| !w.is_empty()) {
                    text.push_str(&format!("\nwarnings:\n{}", violations(&v["report"]["warnings"])));
                }
                if v["consumer_checks"].is_array() {
                    text.push_str(&format!("\n{}", consumer_checks(&v["consumer_checks"])));
                }
                text
            });
            if v["valid"] != true {
                return Err(Fail(3, "the document is invalid".into()));
            }
            if incompatible {
                return Err(Fail(3, "running consumers would refuse the document".into()));
            }
        }
        ConfigCmd::Publish { t, file, message, expect_seq, schema_version, force } => {
            let (content, format) = read_raw(&file)?;
            let body = json!({"content": content, "format": format, "message": message, "expected_seq": expect_seq, "schema_version": schema_version, "force": force});
            let v = c.send("POST", &format!("{}/versions", t.path()), Some(body))?;
            show(out, &v, |v| format!("published {}@{} #{} ({})", t.a.app, t.env, v["seq"], s(&v["content_hash"])));
        }
        ConfigCmd::Promote { t, from, message, expect_seq, from_seq, force, dry_run } => {
            if dry_run {
                let v = c.send("GET", &format!("{}/promote?from={from}", t.path()), None)?;
                show(out, &v, |v| {
                    let mut text = format!(
                        "{from} #{} → {} (now #{}), schema version {}\n{}",
                        v["from"]["seq"],
                        t.env,
                        s(&v["to"]["seq"]),
                        v["schema_version"],
                        if v["unchanged"] == true { "(no differences)".into() } else { changes(&v["changes"]) }
                    );
                    for (label, key) in [("kept from", "kept"), ("left out, not in", "left_out")] {
                        if let Some(p) = v[key].as_array().filter(|a| !a.is_empty()) {
                            text.push_str(&format!("\n{label} {}: {}", t.env, p.iter().map(s).collect::<Vec<_>>().join(", ")));
                        }
                    }
                    if v["valid"] != true {
                        text.push_str(&format!("\nINVALID:\n{}", violations(&v["report"]["violations"])));
                    }
                    text.push_str(&format!("\n{}", consumer_checks(&v["consumer_checks"])));
                    text
                });
                if v["valid"] != true || consumers_refusing(&v["consumer_checks"]) {
                    return Err(Fail(3, "the promotion would be refused".into()));
                }
            } else {
                let body =
                    json!({"from": from, "message": message, "expected_seq": expect_seq, "expected_source_seq": from_seq, "force": force});
                let v = c.send("POST", &format!("{}/promote", t.path()), Some(body))?;
                show(out, &v, |v| format!("published {}@{} #{} from {from} #{}", t.a.app, t.env, v["seq"], v["promoted_from"]["seq"]));
            }
        }
        ConfigCmd::Versions { t, limit } => {
            let v = c.send("GET", &format!("{}/versions?limit={limit}", t.path()), None)?;
            show(out, &v, |v| {
                let rows: Vec<Value> = v["versions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|x| {
                        let mut x = x.clone();
                        x["note"] = json!(match (x["is_head"] == true, x["rollback_of_seq"].as_i64()) {
                            (true, Some(r)) => format!("current, rollback to #{r}"),
                            (true, None) => "current".into(),
                            (false, Some(r)) => format!("rollback to #{r}"),
                            _ => String::new(),
                        });
                        x
                    })
                    .collect();
                table(
                    &json!(rows),
                    &[
                        ("SEQ", "seq"),
                        ("SCHEMA", "schema_version"),
                        ("AUTHOR", "author"),
                        ("CREATED", "created_at"),
                        ("", "note"),
                        ("MESSAGE", "message"),
                    ],
                )
            });
        }
        ConfigCmd::Show { t, seq } => {
            let seq = match seq {
                Some(s) => s,
                None => c.send("GET", &format!("{}/versions?limit=1", t.path()), None)?["versions"][0]["seq"]
                    .as_i64()
                    .ok_or_else(|| Fail(5, format!("nothing is published in {}", t.env)))?,
            };
            let v = c.send("GET", &format!("{}/versions/{seq}", t.path()), None)?;
            show(out, &v, |v| serde_json::to_string_pretty(&v["document"]).unwrap_or_default());
        }
        ConfigCmd::Diff { t, from, to } => {
            let mut q = Vec::new();
            if let Some(f) = from {
                q.push(format!("from={f}"));
            }
            if let Some(x) = to {
                q.push(format!("to={x}"));
            }
            let v = c.send("GET", &format!("{}/diff?{}", t.path(), q.join("&")), None)?;
            show(out, &v, |v| format!("#{} → #{}\n{}", s(&v["from_seq"]), s(&v["to_seq"]), changes(&v["changes"])));
        }
        ConfigCmd::Compare { t, from_env, to_env } => {
            let v = c.send("GET", &format!("{}/diff?from_env={from_env}&to_env={to_env}", t.path()), None)?;
            show(out, &v, |v| format!("{from_env} #{} → {to_env} #{}\n{}", v["from"]["seq"], v["to"]["seq"], changes(&v["changes"])));
        }
        ConfigCmd::Rollback { t, to, message, expect_seq } => {
            let v = c.send(
                "POST",
                &format!("{}/rollback", t.path()),
                Some(json!({"to_seq": to, "message": message, "expected_seq": expect_seq})),
            )?;
            show(out, &v, |v| format!("published {}@{} #{} with the content of #{to}", t.a.app, t.env, v["seq"]));
        }
    }
    Ok(())
}

// ---------- HTTP ----------

struct Client {
    base: String,
    token: Option<String>,
    agent: ureq::Agent,
}

impl Client {
    fn new(server: Option<String>, token: Option<String>) -> R<Client> {
        let base = server.ok_or_else(|| Fail(2, "no server: pass --server or set TALLYSET_SERVER".into()))?;
        let base = base.trim_end_matches('/').to_string();
        if base.starts_with("http://") && !is_loopback_url(&base) {
            eprintln!("warning: {base} is plain HTTP; tokens cross the network unencrypted");
        }
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .user_agent(concat!("tallyset-cli/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Ok(Client { base, token, agent })
    }

    fn send(&self, method: &str, path: &str, body: Option<Value>) -> R<Value> {
        let token =
            self.token.as_deref().ok_or_else(|| Fail(2, "no token: pass --token, set TALLYSET_TOKEN, or run `tallyset login`".into()))?;
        self.raw(method, path, body, &[("authorization", &format!("Bearer {token}"))]).map(|(v, _)| v)
    }

    fn raw(&self, method: &str, path: &str, body: Option<Value>, headers: &[(&str, &str)]) -> R<(Value, Option<String>)> {
        let mut b = ureq::http::Request::builder().method(method).uri(format!("{}{path}", self.base));
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let res = match body {
            Some(v) => self.agent.run(b.header("content-type", "application/json").body(v.to_string()).map_err(|e| e.to_string())?),
            None => self.agent.run(b.body(()).map_err(|e| e.to_string())?),
        };
        let mut res = res.map_err(|e| Fail(1, format!("cannot reach {}: {e}", self.base)))?;
        let status = res.status().as_u16();
        let cookie = res.headers().get("set-cookie").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let text = res.body_mut().read_to_string().unwrap_or_default();
        let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            return Ok((v, cookie));
        }
        let code = match status {
            400 | 422 => 3,
            409 => 4,
            401 | 403 | 404 => 5,
            _ => 1,
        };
        let e = &v["error"];
        let mut msg = if e.is_object() { format!("{} ({})", s(&e["message"]), s(&e["code"])) } else { format!("HTTP {status}") };
        if let Some(vs) = e["details"]["report"]["violations"].as_array().filter(|a| !a.is_empty()) {
            msg.push_str(&format!(":\n{}", violations(&json!(vs))));
        }
        if let Some(seq) = e["details"]["actual_seq"].as_i64() {
            msg.push_str(&format!(" — the environment is at #{seq}"));
        }
        if e["details"]["consumer_checks"].is_array() {
            msg.push_str(&format!("\n{}", consumer_checks(&e["details"]["consumer_checks"])));
        }
        Err(Fail(code, msg))
    }

    fn login(&self, username: &str, password: &str, name: &str) -> R<String> {
        let (v, cookie) = self.raw("POST", "/api/v1/session", Some(json!({"username": username, "password": password})), &[])?;
        let cookie =
            cookie.and_then(|c| c.split(';').next().map(str::to_owned)).ok_or_else(|| Fail(1, "the server set no session".into()))?;
        let csrf = s(&v["csrf"]);
        let (t, _) = self.raw("POST", "/api/v1/tokens", Some(json!({"name": name})), &[("cookie", &cookie), ("x-csrf-token", &csrf)])?;
        let _ = self.raw("DELETE", "/api/v1/session", None, &[("cookie", &cookie), ("x-csrf-token", &csrf)]);
        Ok(s(&t["token"]))
    }
}

fn is_loopback_url(url: &str) -> bool {
    // Parsed, so `http://127.0.0.1@evil.example` and `http://127.evil.example` are not loopback.
    let Some(host) = url.parse::<ureq::http::Uri>().ok().and_then(|u| u.host().map(str::to_owned)) else {
        return false;
    };
    host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

// ---------- files ----------

fn read_raw(path: &PathBuf) -> R<(String, &'static str)> {
    let format = Format::from_path(&path.to_string_lossy())
        .ok_or_else(|| Fail(3, format!("{}: use a .json, .yaml, .yml or .toml file", path.display())))?;
    let content = std::fs::read_to_string(path).map_err(|e| Fail(1, format!("cannot read {}: {e}", path.display())))?;
    let name = match format {
        Format::Json => "json",
        Format::Yaml => "yaml",
        Format::Toml => "toml",
    };
    Ok((content, name))
}

fn read_doc(path: &PathBuf) -> R<Value> {
    let (content, format) = read_raw(path)?;
    let doc = tallyset_core::document::parse(content.as_bytes(), Format::parse(format).expect("known format"))
        .map_err(|e| Fail(3, format!("{}: {e}", path.display())))?;
    Ok(doc.value)
}

// ---------- output ----------

fn s(v: &Value) -> String {
    match v {
        // Text from consumers and other users reaches a terminal: no escape sequences, no line breaks.
        Value::String(x) => x.chars().map(|c| if c.is_control() { ' ' } else { c }).collect(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn say(out: Output, j: Value, text: impl FnOnce() -> String) {
    match out {
        Output::Json => println!("{j}"),
        Output::Text => println!("{}", text()),
    }
}

fn show(out: Output, v: &Value, text: impl FnOnce(&Value) -> String) {
    match out {
        Output::Json => println!("{}", serde_json::to_string_pretty(v).unwrap_or_default()),
        Output::Text => println!("{}", text(v)),
    }
}

fn print_token(out: Output, token: &str) {
    match out {
        Output::Json => println!("{}", json!({ "token": token })),
        Output::Text => {
            println!("{token}");
            eprintln!("(shown once; store it in a secret manager or TALLYSET_TOKEN)");
        }
    }
}

fn table(rows: &Value, cols: &[(&str, &str)]) -> String {
    let rows: Vec<Vec<String>> = rows.as_array().into_iter().flatten().map(|r| cols.iter().map(|(_, k)| s(&r[*k])).collect()).collect();
    if rows.is_empty() {
        return "(none)".into();
    }
    let widths: Vec<usize> =
        cols.iter().enumerate().map(|(i, (h, _))| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0).max(h.len())).collect();
    let line = |cells: Vec<String>| {
        cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect::<Vec<_>>().join("  ").trim_end().to_string()
    };
    let mut out = vec![line(cols.iter().map(|(h, _)| h.to_string()).collect())];
    out.extend(rows.into_iter().map(line));
    out.join("\n")
}

fn token_table(v: &Value) -> String {
    table(
        v,
        &[
            ("ID", "id"),
            ("NAME", "name"),
            ("PREFIX", "prefix"),
            ("CREATED", "created_at"),
            ("EXPIRES", "expires_at"),
            ("REVOKED", "revoked_at"),
            ("LAST USED", "last_used_at"),
        ],
    )
}

fn summary_line(a: &Value) -> String {
    let st = &a["states"];
    format!(
        "{} consumers: {} confirmed, {} applied, {} delivered, {} pending, {} rejected, {} failed, {} stale",
        a["consumers"], st["confirmed"], st["applied"], st["delivered"], st["pending"], st["rejected"], st["failed"], a["stale"]
    )
}

fn violations(v: &Value) -> String {
    v.as_array()
        .into_iter()
        .flatten()
        .map(|x| {
            format!(
                "  {}: {} [{}]",
                if s(&x["pointer"]).is_empty() { "/".into() } else { s(&x["pointer"]) },
                s(&x["message"]),
                s(&x["keyword"])
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn consumers_refusing(checks: &Value) -> bool {
    checks.as_array().is_some_and(|a| a.iter().any(|c| c["compatible"] == false))
}

fn consumer_checks(checks: &Value) -> String {
    let lines: Vec<String> = checks
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let mut who = format!("{} running instance(s) built for schema version {}", c["consumers"], c["schema_version"]);
            let names: Vec<&str> = c["instances"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !names.is_empty() {
                let more = c["consumers"].as_u64().unwrap_or(0).saturating_sub(names.len() as u64);
                let more = if more > 0 { format!(" and {more} more") } else { String::new() };
                who = format!("{who} ({}{more})", names.join(", "));
            }
            match c["compatible"].as_bool() {
                Some(true) => format!("  ok   {who}"),
                Some(false) => format!("  FAIL {who} would refuse it:\n{}", violations(&c["report"]["violations"]).replace("\n", "\n  ")),
                None => format!("  ?    {who}: that schema version was never pushed"),
            }
        })
        .collect();
    if lines.is_empty() { "consumers: none declared a schema version".into() } else { format!("consumers:\n{}", lines.join("\n")) }
}

fn impact(v: &Value) -> String {
    let mut out = vec![format!("verdict: {}", s(&v["verdict"]))];
    for c in v["changes"].as_array().into_iter().flatten() {
        out.push(format!("  {:<10} {}: {}", s(&c["verdict"]), s(&c["pointer"]), s(&c["message"])));
    }
    for e in v["environments"].as_array().into_iter().flatten() {
        if e["valid"] == true {
            out.push(format!("  {} #{}: still valid", s(&e["environment"]), e["seq"]));
        } else {
            out.push(format!(
                "  {} #{}: INVALID under this schema\n{}",
                s(&e["environment"]),
                e["seq"],
                violations(&e["report"]["violations"])
            ));
        }
    }
    out.join("\n")
}

fn changes(v: &Value) -> String {
    let lines: Vec<String> = v
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| match s(&c["kind"]).as_str() {
            "added" => format!("+ {} = {}", s(&c["pointer"]), c["after"]),
            "removed" => format!("- {} (was {})", s(&c["pointer"]), c["before"]),
            _ => format!("~ {}: {} → {}", s(&c["pointer"]), c["before"], c["after"]),
        })
        .collect();
    if lines.is_empty() { "(no differences)".into() } else { lines.join("\n") }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_loopback_host_counts_as_loopback() {
        for u in ["http://localhost:8470", "http://127.0.0.1:8470/x", "http://[::1]:8470"] {
            assert!(super::is_loopback_url(u), "{u}");
        }
        for u in ["http://127.0.0.1@evil.example", "http://127.evil.example", "http://tallyset.internal:8470"] {
            assert!(!super::is_loopback_url(u), "{u}");
        }
    }
}
