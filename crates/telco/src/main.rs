//! Command-line entry point for the telecom billing toolkit.

use telco::{complaints, dispatch, evidence, finance, migration};

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde::Deserialize;
use telco_core::{
    Limits, PeriodState, PriceBook, Refusal, Subscription, Totals, UsageRecord, compile, money,
    period::parse_date, rate, refusal::codes, run_golden, totals,
};

#[derive(Parser)]
#[command(
    name = "telco",
    version,
    about = "Telecom billing: price books, rating and the explainable bill"
)]
struct Cli {
    /// Use the Desk edge for operator service requests (local demo: `http://localhost:9400`).
    #[arg(long, global = true, env = "TELCO_EDGE")]
    edge: Option<String>,
    #[command(subcommand)]
    command: Command,
}

/// The two base URLs: through the edge when one is given, else as configured.
fn through(edge: Option<&str>, contractd: String, billd: String) -> (String, String) {
    match edge {
        Some(e) => {
            let e = e.trim_end_matches('/');
            (format!("{e}/api/contractd"), format!("{e}/api/billd"))
        }
        None => (contractd, billd),
    }
}

#[derive(Subcommand)]
enum Command {
    /// Review complaint coverage and prepare a German publication draft offline.
    Complaints {
        #[command(subcommand)]
        command: complaints::Command,
    },
    /// Compare sealed invoices with independent sender receipts offline.
    Dispatch {
        #[command(subcommand)]
        command: dispatch::Command,
    },
    /// Prepare and verify an offline billing assurance pack.
    Evidence {
        #[command(subcommand)]
        command: evidence::Command,
    },
    /// Find issued finance exports and reconcile imported turnover.
    Finance {
        #[command(subcommand)]
        command: finance::Command,
    },
    /// Validate a legacy snapshot or rehearse billing offline.
    Migration {
        #[command(subcommand)]
        command: migration::Command,
    },
    /// Work with price books.
    Price {
        #[command(subcommand)]
        command: PriceCommand,
    },
    /// Write a sealed invoice's rating fixture to stdout.
    Export {
        /// Invoice number or UUID.
        bill: String,
        #[command(flatten)]
        service: BillService,
    },
    /// Play a year through running services and prove that every cent adds up.
    Demo {
        /// contractd's base URL.
        #[arg(long, default_value = "http://127.0.0.1:9401", env = "TELCO_CONTRACTD")]
        contractd: String,
        /// billd's base URL.
        #[arg(long, default_value = "http://127.0.0.1:9402", env = "TELCO_BILLD")]
        billd: String,
        /// accountingd's base URL.
        #[arg(
            long,
            default_value = "http://127.0.0.1:9404",
            env = "TELCO_ACCOUNTING_URL"
        )]
        accountingd: String,
        /// Usage service used by the reference estate.
        #[arg(
            long,
            default_value = "http://127.0.0.1:9403",
            env = "TELCO_USAGED_URL"
        )]
        usaged: String,
        /// chargingd’s base URL.
        #[arg(
            long,
            default_value = "http://127.0.0.1:9405",
            env = "TELCO_CHARGING_URL"
        )]
        chargingd: String,
        /// The API token (read from `TELCO_TOKEN`; never printed; not needed with `--edge`).
        #[arg(long, env = "TELCO_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
    /// Follow contract, billing and usage events as they happen (Ctrl-C ends it).
    Listen {
        /// Only these types: `bill` (every bill event), `contract.ended`, `de.telco.subscription.`.
        #[arg(long = "type", value_delimiter = ',')]
        types: Vec<String>,
        /// Only events matching this Subscriptions API filter list (JSON), e.g.
        /// `[{"exact":{"subject":"contract/…"}}]`; with `--type`, both must match.
        #[arg(long)]
        filter: Option<String>,
        /// Print the envelopes as JSON, one per line.
        #[arg(long)]
        json: bool,
        /// Print what happened before, too.
        #[arg(long)]
        all: bool,
        /// contractd's base URL.
        #[arg(long, default_value = "http://127.0.0.1:9401", env = "TELCO_CONTRACTD")]
        contractd: String,
        /// billd's base URL.
        #[arg(long, default_value = "http://127.0.0.1:9402", env = "TELCO_BILLD")]
        billd: String,
        /// Fixed-line mediation service origin for the cursor feed.
        #[arg(
            long,
            default_value = "http://127.0.0.1:9403",
            env = "TELCO_USAGED_URL"
        )]
        usaged: String,
        /// The API token (read from `TELCO_TOKEN`; never printed; not needed with `--edge`).
        #[arg(long, env = "TELCO_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Receive pushed deliveries on this address instead (`127.0.0.1:9199`).
        #[arg(long)]
        webhook: Option<String>,
        /// The subscriber's signing secret, for `--webhook` (read from `TELCO_WEBHOOK_SECRET`).
        #[arg(
            long,
            env = "TELCO_WEBHOOK_SECRET",
            hide_env_values = true,
            requires = "webhook"
        )]
        secret: Option<String>,
        /// Register a webhook on both services pointing here (`--webhook`, default
        /// `127.0.0.1:9199`), receive its signed deliveries, and remove it on Ctrl-C.
        #[arg(long, conflicts_with_all = ["secret", "all"])]
        subscribe: bool,
    },
    /// The event contract: every type, and each one's JSON Schema.
    Events {
        #[command(subcommand)]
        command: EventsCommand,
    },
    /// Why each line of a sealed bill costs what it costs: claims, evidence and verdict.
    Why {
        /// The bill's id.
        bill: String,
        /// One line, counted from 1.
        line: Option<usize>,
        /// Print billd's explanation as JSON.
        #[arg(long)]
        json: bool,
        /// billd's base URL.
        #[arg(long, default_value = "http://127.0.0.1:9402", env = "TELCO_BILLD")]
        url: String,
        /// The API token (read from `TELCO_TOKEN`; never printed; not needed with `--edge`).
        #[arg(long, env = "TELCO_TOKEN", hide_env_values = true)]
        token: Option<String>,
    },
}

#[derive(clap::Args)]
struct BillService {
    /// billd base URL (or use the global --edge option).
    #[arg(long, default_value = "http://127.0.0.1:9402", env = "TELCO_BILLD")]
    url: String,
    /// Operator credential for a direct service connection.
    #[arg(long, env = "TELCO_TOKEN", hide_env_values = true)]
    token: Option<String>,
}

/// How `price diff` prints.
#[derive(Clone, Copy, clap::ValueEnum)]
enum Format {
    /// A table for the terminal.
    Text,
    /// One JSON document.
    Json,
    /// A Markdown table for a pull request.
    Markdown,
}

#[derive(Subcommand)]
enum EventsCommand {
    /// Every type: who emits it and what it means.
    List,
    /// The JSON Schema of one type's data, or with `--out` all of them as files.
    Schema {
        /// A type (`de.telco.bill.sealed` or `bill.sealed`).
        r#type: Option<String>,
        /// Write every schema to this directory (`schemas/events/v1`).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// The whole contract as an `AsyncAPI` 3.0 document, for code generators.
    Asyncapi,
}

#[derive(Subcommand)]
enum PriceCommand {
    /// Replay a saved invoice offline, or export its fixture with --from-bill.
    Test {
        /// JSON rating fixture.
        #[arg(required_unless_present = "from_bill", conflicts_with = "from_bill")]
        fixture: Option<PathBuf>,
        /// An original price-book directory. Repeat for multi-book bills.
        #[arg(long = "book", requires = "fixture")]
        books: Vec<PathBuf>,
        /// Export the fixture for this invoice number or UUID to stdout.
        #[arg(long)]
        from_bill: Option<String>,
        #[command(flatten)]
        service: BillService,
    },
    /// Grade explanation cases offline: each must reproduce its hand-written briefing.
    Explain {
        /// Case files, or directories of `*.json` cases.
        #[arg(required = true)]
        cases: Vec<PathBuf>,
        /// An original price-book directory. Repeat for multi-book bills.
        #[arg(long = "book", required = true)]
        books: Vec<PathBuf>,
    },
    /// Compare two versions of a book: who pays more, who less, by how much.
    Diff {
        /// The old book directory.
        old: PathBuf,
        /// The new book directory.
        new: PathBuf,
        /// Output.
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
    /// Print the JSON Schema of a book file, for editors (`#:schema` first line).
    Schema,
    /// Compile a book and run its golden tests.
    Check {
        /// The book directory (contains book.toml).
        book: PathBuf,
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
    /// What a plan will cost from a day: the first bill, the next, each price step — the
    /// sentence a shop shows, from the same composition that bills.
    Quote {
        /// The book directory (contains book.toml).
        book: PathBuf,
        /// The plan id.
        #[arg(long)]
        plan: String,
        /// The first day of service, YYYY-MM-DD.
        #[arg(long)]
        start: String,
        /// Print one JSON document (as billd's GET /quote answers) instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Rate one plan for one month and print lines, explanations and totals.
    Rate {
        /// The book directory (contains book.toml).
        book: PathBuf,
        /// The plan id.
        #[arg(long)]
        plan: String,
        /// The contract start, YYYY-MM-DD.
        #[arg(long)]
        start: String,
        /// The contract end, YYYY-MM-DD.
        #[arg(long)]
        end: Option<String>,
        /// The month, YYYY-MM.
        #[arg(long)]
        period: String,
        /// A TOML file with `usage = [{ id, kind, date, quantity }, …]`.
        #[arg(long)]
        usage: Option<PathBuf>,
        /// Print one JSON document instead of text.
        #[arg(long)]
        json: bool,
    },
}

const EXIT_FAILED: u8 = 1;
const EXIT_REFUSED: u8 = 2;

fn main() -> ExitCode {
    let cli = Cli::parse();
    let style = Style::detect();
    match cli.command {
        Command::Evidence { command } => evidence::run(command),
        Command::Complaints { command } => complaints::run(&command),
        Command::Dispatch { command } => dispatch::run(command),
        Command::Finance { command } => finance::run(command),
        Command::Migration { command } => migration::run(command),
        Command::Demo {
            contractd,
            billd,
            accountingd,
            chargingd,
            usaged,
            token,
        } => {
            let usaged = cli.edge.as_deref().map_or(usaged, |edge| {
                format!("{}/api/usaged", edge.trim_end_matches('/'))
            });
            let chargingd = cli.edge.as_deref().map_or(chargingd, |edge| {
                format!("{}/api/chargingd", edge.trim_end_matches('/'))
            });
            let accountingd = cli.edge.as_deref().map_or(accountingd, |edge| {
                format!("{}/api/accountingd", edge.trim_end_matches('/'))
            });
            let (contractd, billd) = through(cli.edge.as_deref(), contractd, billd);
            demo(
                telco::demo::Target {
                    contractd,
                    billd,
                    accountingd,
                    chargingd,
                    usaged: Some(usaged),
                    token: token.unwrap_or_default(),
                },
                style,
            )
        }
        Command::Export { bill, service } => export_case(cli.edge.as_deref(), &service, &bill),
        Command::Why {
            bill,
            line,
            json,
            url,
            token,
        } => {
            let (_, url) = through(cli.edge.as_deref(), String::new(), url);
            why(&bill, line, json, &url, &token.unwrap_or_default(), style)
        }
        Command::Listen {
            types,
            filter,
            json,
            all,
            contractd,
            billd,
            usaged,
            token,
            webhook,
            secret,
            subscribe,
        } => {
            let (contractd, billd) = through(cli.edge.as_deref(), contractd, billd);
            let usaged = cli.edge.as_deref().map_or(usaged, |e| {
                format!("{}/api/usaged", e.trim_end_matches('/'))
            });
            let webhook = match (webhook, subscribe) {
                (None, true) => Some("127.0.0.1:9199".to_owned()),
                (w, _) => w,
            };
            let secret = if subscribe {
                WebhookSecret::Register
            } else {
                WebhookSecret::Given(secret)
            };
            let filters = match telco::listen::filters(&types, filter.as_deref()) {
                Ok(f) => f,
                Err(why) => {
                    eprintln!("{} {why}", style.bad("✗"));
                    return ExitCode::from(EXIT_FAILED);
                }
            };
            listen(
                filters, json, all, contractd, billd, usaged, token, webhook, secret, style,
            )
        }
        Command::Events { command } => events(command, style),
        Command::Price { command } => price(command, cli.edge.as_deref(), style),
    }
}

fn price(command: PriceCommand, edge: Option<&str>, style: Style) -> ExitCode {
    match command {
        PriceCommand::Test {
            fixture,
            books,
            from_bill,
            service,
        } => {
            if let Some(reference) = from_bill {
                export_case(edge, &service, &reference)
            } else if let Some(path) = fixture {
                match verify_case(&path, &books) {
                    Ok(summary) => {
                        println!("{summary}");
                        ExitCode::SUCCESS
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        ExitCode::FAILURE
                    }
                }
            } else {
                ExitCode::from(EXIT_REFUSED)
            }
        }
        PriceCommand::Check { book, json } => check(&book, json, style),
        PriceCommand::Explain { cases, books } => explain_cases(&cases, &books, style),
        PriceCommand::Diff { old, new, format } => diff(&old, &new, format, style),
        PriceCommand::Schema => {
            println!(
                "{}",
                serde_json::to_string_pretty(&telco_core::schema::json_schema())
                    .unwrap_or_default()
            );
            ExitCode::SUCCESS
        }
        PriceCommand::Quote {
            book,
            plan,
            start,
            json,
        } => quote_cmd(&book, &plan, &start, json, style),
        PriceCommand::Rate {
            book,
            plan,
            start,
            end,
            period,
            usage,
            json,
        } => rate_cmd(
            &book,
            plan,
            &start,
            end.as_deref(),
            &period,
            usage.as_deref(),
            json,
            style,
        ),
    }
}

#[derive(Clone, Copy)]
struct Style {
    color: bool,
}

impl Style {
    /// Colour on a terminal, unless `NO_COLOR` is set (<https://no-color.org>).
    fn detect() -> Self {
        Self {
            color: std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()),
        }
    }

    const fn colour(self) -> bool {
        self.color
    }

    fn bold(self, s: &str) -> String {
        self.paint("1", s)
    }

    fn paint(self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_owned()
        }
    }

    fn ok(self, s: &str) -> String {
        self.paint("32", s)
    }

    fn bad(self, s: &str) -> String {
        self.paint("31", s)
    }

    fn dim(self, s: &str) -> String {
        self.paint("2", s)
    }
}

fn refused(r: &Refusal, json: bool) -> ExitCode {
    if json {
        println!("{}", serde_json::json!({ "refusal": r }));
    } else {
        eprintln!("{r}");
    }
    ExitCode::from(EXIT_REFUSED)
}

/// Reads every `*.toml` below `dir` as `(relative path, bytes)`, sorted, within limits.
fn read_book(dir: &Path) -> Result<Vec<(String, Vec<u8>)>, Refusal> {
    let limits = Limits::default();
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| {
            Refusal::new(
                codes::BOOK_MISSING,
                format!("cannot read {}: {e}", d.display()),
            )
        })?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "toml") {
                let rel = path
                    .strip_prefix(dir)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                if rel.starts_with("usage") {
                    continue;
                }
                let meta = entry.metadata().map_err(|e| {
                    Refusal::new(codes::BOOK_MISSING, format!("cannot read {rel}: {e}"))
                })?;
                if usize::try_from(meta.len()).unwrap_or(usize::MAX) > limits.file_bytes {
                    return Err(Refusal::new(
                        codes::BOOK_LIMIT,
                        format!(
                            "{} bytes exceed the limit of {}",
                            meta.len(),
                            limits.file_bytes
                        ),
                    )
                    .at(rel));
                }
                let bytes = std::fs::read(&path).map_err(|e| {
                    Refusal::new(codes::BOOK_MISSING, format!("cannot read {rel}: {e}"))
                })?;
                out.push((rel, bytes));
                if out.len() > limits.files {
                    return Err(Refusal::new(
                        codes::BOOK_LIMIT,
                        format!("more than {} files", limits.files),
                    ));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn load(dir: &Path) -> Result<PriceBook, Refusal> {
    compile(&read_book(dir)?)
}

fn runtime() -> Option<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .ok()
}

fn export_case(edge: Option<&str>, service: &BillService, reference: &str) -> ExitCode {
    use std::io::Write;
    let Some(rt) = runtime() else {
        return ExitCode::FAILURE;
    };
    let (_, url) = through(edge, String::new(), service.url.clone());
    let token = if edge.is_some() {
        None
    } else {
        service.token.as_deref()
    };
    let result = rt
        .block_on(telco::replay::export(&url, reference, token))
        .and_then(|bytes| {
            std::io::stdout()
                .lock()
                .write_all(&bytes)
                .map_err(|e| e.to_string())
        });
    if let Err(error) = result {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn verify_case(path: &Path, dirs: &[PathBuf]) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let case: telco_core::replay::BillReplay =
        serde_json::from_reader(std::io::BufReader::new(file))
            .map_err(|e| format!("Ungültiger Prüffall: {e}"))?;
    let books = load_books(dirs)?;
    let rated = case.verify(&|reference| books.get(reference))?;
    Ok(format!(
        "{} stimmt überein · {} Positionen · {}",
        case.number,
        rated.totals.lines.len(),
        money::eur(rated.totals.gross)
    ))
}

fn demo(target: telco::demo::Target, style: Style) -> ExitCode {
    let Some(rt) = runtime() else {
        return ExitCode::from(EXIT_FAILED);
    };
    eprintln!("{}", style.dim("Ein Jahr wird gespielt: drei Kunden, ein Tarifwechsel, Verbrauch, ein Storno, ein Vertragsende …"));
    match rt.block_on(telco::demo::run(target)) {
        Err(why) => {
            eprintln!("{} {why}", style.bad("✗"));
            ExitCode::from(EXIT_REFUSED)
        }
        Ok(out) => {
            for f in &out.findings {
                println!("{} {f}", style.bad("✗"));
            }
            let sentence = out.sentence();
            if out.findings.is_empty() {
                println!("{} {sentence}", style.ok("✓"));
                ExitCode::SUCCESS
            } else {
                println!("{sentence}");
                ExitCode::from(EXIT_FAILED)
            }
        }
    }
}

/// Compiles each book directory, keyed `book@version`.
fn load_books(dirs: &[PathBuf]) -> Result<std::collections::BTreeMap<String, PriceBook>, String> {
    let mut books = std::collections::BTreeMap::new();
    for dir in dirs {
        let book = load(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let reference = format!("{}@{}", book.id(), book.version());
        if books.insert(reference.clone(), book).is_some() {
            return Err(format!("Doppeltes Preisbuch: {reference}"));
        }
    }
    Ok(books)
}

/// The largest case file graded; a replay of a large business bill stays well below.
const MAX_CASE: u64 = 4 * 1024 * 1024;

fn case_files(paths: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut found: Vec<PathBuf> = std::fs::read_dir(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect();
            found.sort();
            out.extend(found);
        } else {
            out.push(path.clone());
        }
    }
    if out.is_empty() {
        return Err("Keine Fälle gefunden (*.json).".into());
    }
    Ok(out)
}

fn read_case(path: &Path) -> Result<telco_core::explain::Case, String> {
    let size = std::fs::metadata(path).map_err(|e| format!("{e}"))?.len();
    if size > MAX_CASE {
        return Err(format!("größer als {} MiB", MAX_CASE / 1024 / 1024));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("{e}"))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("kein Erklärungsfall: {e}"))
}

fn explain_cases(paths: &[PathBuf], dirs: &[PathBuf], style: Style) -> ExitCode {
    let (files, books) = match (case_files(paths), load_books(dirs)) {
        (Ok(f), Ok(b)) => (f, b),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("{} {e}", style.bad("✗"));
            return ExitCode::from(EXIT_FAILED);
        }
    };
    let mut passed = 0;
    for path in &files {
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let outcome = read_case(path).and_then(|case| {
            let explained = case.explain(&|r| books.get(r));
            let line = case
                .line
                .checked_sub(1)
                .and_then(|i| explained.lines.get(i));
            telco_core::explain::grade(&case.briefing, line)
                .map(|()| case.about)
                .map_err(|f| f.german())
        });
        match outcome {
            Ok(about) => {
                passed += 1;
                println!("{} {name}  {}", style.ok("✓"), style.dim(&about));
            }
            Err(why) => println!("{} {name}: {why}", style.bad("✗")),
        }
    }
    println!("\n{passed} von {} Fällen bestanden.", files.len());
    if passed == files.len() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_FAILED)
    }
}

fn why(
    bill: &str,
    line: Option<usize>,
    json: bool,
    url: &str,
    token: &str,
    style: Style,
) -> ExitCode {
    let Some(rt) = runtime() else {
        return ExitCode::from(EXIT_FAILED);
    };
    let mut explained = match rt.block_on(telco::why::explanation(url, token, bill)) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("{} {e}", style.bad("✗"));
            return ExitCode::from(EXIT_FAILED);
        }
    };
    if let Some(n) = line {
        explained.lines.retain(|l| l.line == n);
        if explained.lines.is_empty() {
            eprintln!("{} Rechnung {bill} hat keine Zeile {n}", style.bad("✗"));
            return ExitCode::from(EXIT_FAILED);
        }
    }
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&explained).unwrap_or_default()
        );
        return ExitCode::SUCCESS;
    }
    println!("{}", style.dim(&format!("Rechnung {}", explained.number)));
    for l in &explained.lines {
        let amount = l
            .amount
            .parse()
            .map_or_else(|_| l.amount.clone(), money::eur);
        let mark = if l.verdict == telco_core::explain::Verdict::Confirmed {
            style.ok("✓")
        } else {
            style.bad("?")
        };
        println!(
            "\n  {:>2}  {:<44} {:>11}  {mark} {}",
            l.line,
            l.label,
            amount,
            telco::why::verdict(l)
        );
        for c in &l.claims {
            let evidence: Vec<String> = c.cites.iter().map(telco::why::cite).collect();
            println!("      {}", c.text);
            println!(
                "      {}",
                style.dim(&format!("↳ {}", evidence.join(" · ")))
            );
        }
    }
    ExitCode::SUCCESS
}

fn outcome_text(o: &telco_core::diff::Outcome) -> String {
    match o {
        telco_core::diff::Outcome::Gross { amount } => money::eur(*amount),
        telco_core::diff::Outcome::Missing => "—".to_owned(),
        telco_core::diff::Outcome::Refused { code, .. } => format!("({code})"),
    }
}

fn delta_text(d: Option<telco_core::Decimal>) -> String {
    match d {
        None => String::new(),
        Some(d) if d.is_zero() => "±0,00 €".to_owned(),
        Some(d) if d.is_sign_negative() => money::eur(d).replace('-', "−"),
        Some(d) => format!("+{}", money::eur(d)),
    }
}

fn diff(old: &Path, new: &Path, format: Format, style: Style) -> ExitCode {
    let (old, new) = match (load(old), load(new)) {
        (Ok(o), Ok(n)) => (o, n),
        (Err(r), _) | (_, Err(r)) => return refused(&r, matches!(format, Format::Json)),
    };
    let d = telco_core::diff::books(&old, &new);
    match format {
        Format::Json => println!("{}", serde_json::to_string_pretty(&d).unwrap_or_default()),
        Format::Markdown => {
            println!("### Preisbuch `{}` → `{}`\n", d.old, d.new);
            println!("**{}**\n", d.summary());
            println!("| Fall | Monat | vorher | nachher | Differenz |");
            println!("|---|---|--:|--:|--:|");
            for c in d
                .cases
                .iter()
                .filter(|c| c.delta != Some(telco_core::Decimal::ZERO))
            {
                println!(
                    "| {} | {} | {} | {} | **{}** |",
                    c.name.replace('|', "\\|"),
                    c.period,
                    outcome_text(&c.old),
                    outcome_text(&c.new),
                    delta_text(c.delta)
                );
            }
            let same = d
                .cases
                .iter()
                .filter(|c| c.delta == Some(telco_core::Decimal::ZERO))
                .count();
            if same > 0 {
                println!("\n{same} weitere Fälle unverändert.");
            }
        }
        Format::Text => {
            println!("{} {} → {}\n", style.dim("Preisbuch"), d.old, d.new);
            let width = d
                .cases
                .iter()
                .map(|c| c.name.chars().count())
                .max()
                .unwrap_or(4)
                .max(4);
            println!(
                "  {:<width$}  {:>8}  {:>11}  {:>11}  {:>11}",
                "Fall", "Monat", "vorher", "nachher", "Differenz"
            );
            for c in &d.cases {
                let delta = delta_text(c.delta);
                let painted = match c.delta {
                    Some(x) if x > telco_core::Decimal::ZERO => style.bad(&format!("{delta:>11}")),
                    Some(x) if x < telco_core::Decimal::ZERO => style.ok(&format!("{delta:>11}")),
                    Some(_) => style.dim(&format!("{delta:>11}")),
                    None => style.dim(&format!("{:>11}", "—")),
                };
                println!(
                    "  {:<width$}  {:>8}  {:>11}  {:>11}  {painted}",
                    c.name,
                    c.period.to_string(),
                    outcome_text(&c.old),
                    outcome_text(&c.new),
                );
            }
            for p in &d.plans_added {
                println!("  {} {p}", style.ok("neu:"));
            }
            for p in &d.plans_removed {
                println!("  {} {p}", style.bad("entfällt:"));
            }
            println!("\n{}", d.summary());
        }
    }
    ExitCode::SUCCESS
}

fn check(dir: &Path, json: bool, style: Style) -> ExitCode {
    let book = match load(dir) {
        Ok(b) => b,
        Err(r) => return refused(&r, json),
    };
    let results = run_golden(&book);
    let failed = results.iter().filter(|r| !r.passed).count();
    if json {
        println!(
            "{}",
            serde_json::json!({
                "book": book.id(),
                "version": book.version(),
                "hash": book.hash(),
                "plans": book.plans().count(),
                "tests": results,
                "failed": failed,
            })
        );
    } else {
        println!(
            "{} {}  {}  {} · {}",
            book.id(),
            book.version(),
            style.dim(&short_hash(book.hash())),
            plural(book.plans().count(), "plan"),
            plural(results.len(), "test")
        );
        for r in &results {
            if r.passed {
                println!("  {} {}", style.ok("✓"), r.name);
            } else {
                println!("  {} {}", style.bad("✗"), r.name);
                for d in &r.diffs {
                    println!("      {d}");
                }
            }
        }
        if failed == 0 {
            println!("{}", style.ok(&format!("all {} passed", results.len())));
        } else {
            println!(
                "{}",
                style.bad(&format!("{failed} of {} failed", results.len()))
            );
        }
    }
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_FAILED)
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn short_hash(h: &str) -> String {
    h.chars().take(19).collect::<String>() + "…"
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageFile {
    usage: Vec<UsageRecord>,
}

#[allow(clippy::too_many_arguments)]
fn quote_cmd(dir: &Path, plan: &str, start: &str, json: bool, style: Style) -> ExitCode {
    let q = match load(dir)
        .and_then(|book| telco_core::quote::quote(&book, plan, parse_date(start)?))
    {
        Ok(q) => q,
        Err(r) => return refused(&r, json),
    };
    if json {
        println!("{}", serde_json::to_string(&q).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    println!("{}", style.bold(&format!("{} · {}", q.name, q.plan)));
    for (title, bill) in [("Erste Rechnung", &q.first), ("Danach", &q.next)] {
        println!();
        println!(
            "{} {}  {}",
            style.bold(title),
            style.dim(&bill.period.german()),
            money::eur(bill.gross)
        );
        let width = bill
            .lines
            .iter()
            .map(|l| l.label.chars().count())
            .max()
            .unwrap_or(0);
        for l in &bill.lines {
            println!(
                "  {:<width$}  {:>12}",
                l.label,
                money::eur(l.amount),
                width = width
            );
            for why in &l.why {
                println!("    {}", style.dim(why));
            }
        }
    }
    println!();
    println!("{}", style.ok(&q.sentence));
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments, reason = "one argument per flag")]
fn rate_cmd(
    dir: &Path,
    plan: String,
    start: &str,
    end: Option<&str>,
    period: &str,
    usage: Option<&Path>,
    json: bool,
    style: Style,
) -> ExitCode {
    let run = || -> Result<(PriceBook, Vec<telco_core::Charge>, Totals), Refusal> {
        let book = load(dir)?;
        let sub = Subscription {
            window: None,
            plan,
            start: parse_date(start)?,
            end: end.map(parse_date).transpose()?,
        };
        let period = period.parse()?;
        let records = match usage {
            None => Vec::new(),
            Some(p) => {
                let text = std::fs::read_to_string(p).map_err(|e| {
                    Refusal::new(
                        codes::INPUT_INVALID,
                        format!("cannot read {}: {e}", p.display()),
                    )
                })?;
                toml::from_str::<UsageFile>(&text)
                    .map_err(|e| {
                        Refusal::new(codes::INPUT_INVALID, e.message().trim().to_owned())
                            .at(p.display().to_string())
                    })?
                    .usage
            }
        };
        let rated = rate(&book, &sub, &PeriodState::new(period), &records)?;
        let t = totals(&book, &rated.charges)?;
        Ok((book, rated.charges, t))
    };
    let (book, charges, t) = match run() {
        Ok(x) => x,
        Err(r) => return refused(&r, json),
    };
    if json {
        println!(
            "{}",
            serde_json::json!({ "book": book.id(), "hash": book.hash(), "charges": charges, "totals": t })
        );
        return ExitCode::SUCCESS;
    }
    let width = t
        .lines
        .iter()
        .map(|l| l.label.chars().count())
        .max()
        .unwrap_or(0);
    for l in &t.lines {
        println!(
            "{:<width$}  {:>12}",
            l.label,
            money::eur(l.amount),
            width = width
        );
        for id in &l.charges {
            if let Some(c) = charges.iter().find(|c| &c.id == id) {
                println!("  {}", style.dim(&c.explanation));
            }
        }
    }
    for c in charges
        .iter()
        .filter(|c| c.kind == telco_core::ChargeKind::Included)
    {
        println!("  {}", style.dim(&c.explanation));
    }
    println!("{}", "─".repeat(width + 14));
    for r in &t.by_rate {
        println!(
            "{:<width$}  {:>12}",
            format!("netto ({} % USt)", money::german_number(r.rate, 0)),
            money::eur(r.net),
            width = width
        );
        println!(
            "{:<width$}  {:>12}",
            format!("USt {} %", money::german_number(r.rate, 0)),
            money::eur(r.vat),
            width = width
        );
    }
    println!(
        "{:<width$}  {:>12}",
        "Summe",
        money::eur(t.gross),
        width = width
    );
    println!(
        "{}",
        style.dim(&format!(
            "Preisbuch {} {}",
            book.version(),
            short_hash(book.hash())
        ))
    );
    ExitCode::SUCCESS
}

fn events(command: EventsCommand, style: Style) -> ExitCode {
    match command {
        EventsCommand::List => {
            for t in telco_events::CATALOGUE {
                let short = t.name.strip_prefix("de.telco.").unwrap_or(t.name);
                let from = t.source.rsplit(':').next().unwrap_or(t.source);
                println!(
                    "{}  {}  {}",
                    style.bold(&format!("{short:<34}")),
                    style.dim(&format!("{from:<9}")),
                    t.meaning
                );
            }
            ExitCode::SUCCESS
        }
        EventsCommand::Schema {
            r#type: Some(kind),
            out: None,
        } => {
            let kind = if kind.starts_with("de.") {
                kind
            } else {
                format!("de.telco.{kind}")
            };
            if let Some(text) = telco::events::schema_text(&kind) {
                print!("{text}");
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "{} {kind} is not a telco event type — telco events list",
                    style.bad("✗")
                );
                ExitCode::from(EXIT_FAILED)
            }
        }
        EventsCommand::Schema { out: Some(dir), .. } => match telco::events::write_schemas(&dir) {
            Ok(n) => {
                println!("{} {n} schemas in {}", style.ok("✓"), dir.display());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{} {e}", style.bad("✗"));
                ExitCode::from(EXIT_FAILED)
            }
        },
        EventsCommand::Asyncapi => {
            print!("{}", telco::events::asyncapi_text(&[]));
            ExitCode::SUCCESS
        }
        EventsCommand::Schema {
            r#type: None,
            out: None,
        } => {
            eprintln!("name a type, or --out DIR for all of them");
            ExitCode::from(EXIT_FAILED)
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "one argument per flag")]
fn listen(
    filters: cloudevents_kit::filter::Filters,
    json: bool,
    all: bool,
    contractd: String,
    billd: String,
    usaged: String,
    token: Option<String>,
    webhook: Option<String>,
    secret: WebhookSecret,
    style: Style,
) -> ExitCode {
    let Ok(rt) = tokio::runtime::Runtime::new() else {
        return ExitCode::from(EXIT_FAILED);
    };
    let colour = style.colour();
    let print = move |e: &cloudevents_kit::Event| {
        if json {
            println!(
                "{}",
                String::from_utf8_lossy(&cloudevents_kit::json::to_vec(e))
            );
        } else {
            println!("{}", telco::listen::line(e, colour));
        }
    };
    if let Some(addr) = webhook {
        let services = [("contractd", contractd), ("billd", billd)];
        return receive(
            &rt,
            &addr,
            secret,
            &services,
            token.as_deref().unwrap_or_default(),
            filters,
            print,
            style,
        );
    }
    follow(
        &rt,
        [
            ("contractd", contractd, "/events"),
            ("billd", billd, "/events"),
            ("usaged", usaged, "/usage/events"),
        ],
        &token.unwrap_or_default(),
        &filters,
        all,
        print,
        style,
    )
}

/// `telco listen --webhook`: receive deliveries, check each signature, print the events.
#[allow(clippy::too_many_arguments, reason = "one argument per flag")]
fn receive(
    rt: &tokio::runtime::Runtime,
    addr: &str,
    secret: WebhookSecret,
    services: &[(&'static str, String)],
    token: &str,
    filters: cloudevents_kit::filter::Filters,
    print: impl Fn(&cloudevents_kit::Event) + Clone + Send + Sync + 'static,
    style: Style,
) -> ExitCode {
    use telco::listen::{self, Received};
    let given = match secret {
        WebhookSecret::Register => None,
        WebhookSecret::Given(None) => {
            eprintln!(
                "{} --webhook needs the subscriber's secret: --secret or TELCO_WEBHOOK_SECRET (or --subscribe)",
                style.bad("✗")
            );
            return ExitCode::from(EXIT_FAILED);
        }
        WebhookSecret::Given(Some(s)) => match standardwebhooks::Webhook::new(&s) {
            Ok(s) => Some(s),
            Err(why) => {
                eprintln!("{} {why}", style.bad("✗"));
                return ExitCode::from(EXIT_FAILED);
            }
        },
    };
    rt.block_on(async move {
        // Listen first, so the first delivery finds us.
        let listener = match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => l,
            Err(e) => {
                eprintln!("{} cannot listen on {addr}: {e}", style.bad("✗"));
                return ExitCode::from(EXIT_FAILED);
            }
        };
        let client = reqwest::Client::new();
        let mut registered = Vec::new();
        let secrets = if let Some(s) = given {
            vec![s]
        } else {
            let name = listen::webhook_name();
            let url = format!("http://{addr}/");
            let mut secrets = Vec::new();
            for (service, base) in services {
                match listen::subscribe(&client, service, base, token, &name, &url, &filters).await {
                    Ok((r, s)) => {
                        registered.push(r);
                        secrets.push(s);
                    }
                    Err(why) => {
                        eprintln!("{} {}", style.bad("✗"), listen::escape(&why));
                        for r in &registered {
                            let _ = listen::unsubscribe(&client, r, token).await;
                        }
                        return ExitCode::from(EXIT_FAILED);
                    }
                }
            }
            eprintln!(
                "{} webhook {name} registered on {} — removed when this ends",
                style.ok("●"),
                registered.iter().map(|r| r.service).collect::<Vec<_>>().join(" and ")
            );
            secrets
        };
        let wanted = filters;
        let refused = style.bad("refused");
        let app = listen::receiver(secrets, listen::now_unix, move |r| match r {
            Received::Event(e) => {
                if wanted.matches(&e) {
                    print(&e);
                }
            }
            Received::Refused(why) => eprintln!("{refused} a delivery: {}", listen::escape(&why)),
        });
        eprintln!(
            "{} receiving deliveries on http://{addr} — each one's signature is checked (Ctrl-C ends it)",
            style.ok("●")
        );
        let serve = axum::serve(listener, app).with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        });
        let served = serve.await;
        for r in &registered {
            match listen::unsubscribe(&client, r, token).await {
                Ok(()) => eprintln!("{} webhook {} removed from {}", style.ok("●"), r.name, r.service),
                Err(why) => eprintln!("{} {} — remove it with DELETE /webhooks/{}", style.bad("✗"), listen::escape(&why), r.name),
            }
        }
        if served.is_ok() { ExitCode::SUCCESS } else { ExitCode::from(EXIT_FAILED) }
    })
}

/// Where `--webhook`'s secret comes from.
enum WebhookSecret {
    /// `--secret`: a subscriber configured elsewhere.
    Given(Option<String>),
    /// `--subscribe`: registered for this run.
    Register,
}

/// `telco listen`: follow both feeds until Ctrl-C.
#[allow(clippy::too_many_arguments, reason = "one argument per flag")]
fn follow(
    rt: &tokio::runtime::Runtime,
    services: [(&'static str, String, &str); 3],
    token: &str,
    filters: &cloudevents_kit::filter::Filters,
    all: bool,
    print: impl Fn(&cloudevents_kit::Event),
    style: Style,
) -> ExitCode {
    use telco::listen::{self, Feed};
    rt.block_on(async move {
        let client = reqwest::Client::new();
        let mut feeds = services.map(|(name, origin, path)| {
            (
                Feed {
                    name,
                    url: format!("{}{path}", origin.trim_end_matches('/')),
                    after: 0,
                    up: false,
                },
                !all,
            )
        });
        let mut said_waiting = [false; 3];
        eprintln!(
            "{} following contractd, billd and usaged{} — Ctrl-C ends it",
            style.ok("●"),
            if filters.is_empty() {
                String::new()
            } else {
                format!(" ({filters})")
            }
        );
        loop {
            let mut batch = Vec::new();
            for (i, (feed, skip)) in feeds.iter_mut().enumerate() {
                match listen::poll(&client, feed, token, filters).await {
                    Ok(events) => {
                        if !feed.up && said_waiting[i] {
                            eprintln!("{} {} answers again", style.ok("●"), feed.name);
                        }
                        feed.up = true;
                        said_waiting[i] = false;
                        // The first answer without --all only places the cursor.
                        if std::mem::replace(skip, false) {
                            continue;
                        }
                        batch.extend(events);
                    }
                    Err(why) => {
                        if !said_waiting[i] {
                            eprintln!("{} {why} — waiting", style.dim("…"));
                            said_waiting[i] = true;
                        }
                        feed.up = false;
                    }
                }
            }
            for e in listen::merge(batch) {
                print(&e);
            }
            tokio::select! {
                () = tokio::time::sleep(listen::POLL) => {}
                _ = tokio::signal::ctrl_c() => return ExitCode::SUCCESS,
            }
        }
    })
}
