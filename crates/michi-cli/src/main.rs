mod chaos;

use std::io::{self, BufRead, Write};

use michi_codegen::selftest_jit;
use michi_net::selftest_net;
use michi_raft::{run_chaos_suite, selftest_membership, selftest_raft, ChaosConfig};
use michi_shard::{selftest_distributed_txns, selftest_geo, selftest_shard};
use michi_sim::Sim;
use michi_sql::{
    highlight_ansi, selftest_full_sql, selftest_pgwire, selftest_sql, selftest_sql_bench, Session,
};
use michi_storage::{
    run_crash_bench, selftest_htap, selftest_lsm, selftest_replay, selftest_security,
    CrashBenchConfig,
};
use michi_txn::{selftest_ssi, selftest_txn, verify_isolation_contrast};
use michi_verify::{
    check_kv, generate_history, render_history, run_properties, Event, Op, Reply, Verdict,
    DEFAULT_CASES, HISTORY_OPS,
};
use michi_wal::{render_golden, selftest, simd_available};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("sim");
    match cmd {
        "sim" => {
            let seed = flag(&args, "--seed", 42);
            let steps = flag(&args, "--steps", 10_000);
            let nodes = flag(&args, "--nodes", 3);
            let mut sim = Sim::new(seed);
            let digest = sim.run(steps, nodes);
            println!(
                "seed={} steps={} nodes={} digest={:016x} dropped={}",
                seed,
                steps,
                nodes,
                digest,
                sim.dropped()
            );
        }
        "verify" => run_verify(&args),
        "wal" => run_wal(&args),
        "storage" => run_storage(&args),
        "lsm" => run_lsm(&args),
        "bench" => run_bench(&args),
        "txn" => run_txn(&args),
        "shell" => run_shell(&args),
        "net" => run_net(),
        "raft" => run_raft(&args),
        "chaos" => run_chaos(&args),
        "shard" => run_shard(&args),
        "jit" => run_jit(&args),
        "htap" => run_htap(&args),
        "security" => run_security(&args),
        _ => {
            eprintln!(
                "usage: michi sim | verify | wal | storage | lsm | bench crash|sql | txn [--ssi|--verify] | shell [--db <path>] [--eval <sql>] [--demo|--sql-full|--pgwire-test] | net | raft [--chaos|--membership] | chaos | shard [--txns|--geo] | jit [--seed <u64>] [--exprs <u64>] | htap [--seed <u64>] | security [--seed <u64>]"
            );
            std::process::exit(2);
        }
    }
}

fn run_verify(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let cases = flag(args, "--cases", DEFAULT_CASES as u64) as usize;

    if args.iter().any(|a| a == "--render") {
        print!("{}", render_history(seed, &generate_history(seed, HISTORY_OPS)));
        return;
    }
    if args.iter().any(|a| a == "--demo") {
        run_demo();
        return;
    }

    let report = run_properties(seed, cases);
    if args.iter().any(|a| a == "--report") {
        print!("{}", report.render());
        return;
    }
    print!("{}", report.render());
    println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
    if !report.is_ok() {
        std::process::exit(1);
    }
}

fn run_demo() {
    let history = demo_history();
    let verdict = check_kv(&history);
    println!("history: {} events", history.len());
    match verdict {
        Verdict::Linearizable { order } => {
            println!("verdict: LINEARIZABLE (order: {:?})", order);
        }
        Verdict::Violation { counterexample } => {
            println!("verdict: VIOLATION");
            println!("minimal counterexample: {} events", counterexample.len());
            for (index, event) in counterexample.iter().enumerate() {
                println!("  {:>2}: {:?}", index, event);
            }
        }
        Verdict::Invalid(error) => {
            println!("verdict: INVALID ({:?})", error);
            std::process::exit(2);
        }
    }
    let control = vec![
        Event::invoke(1, Op::Put(b"k".to_vec(), b"v".to_vec())),
        Event::respond(1, Reply::Put),
        Event::invoke(2, Op::Get(b"k".to_vec())),
        Event::respond(2, Reply::Get(Some(b"v".to_vec()))),
    ];
    println!("control: {:?}", check_kv(&control));
}

fn demo_history() -> Vec<Event> {
    vec![
        Event::invoke(1, Op::Put(b"k".to_vec(), b"v".to_vec())),
        Event::invoke(2, Op::Put(b"k".to_vec(), b"w".to_vec())),
        Event::respond(1, Reply::Put),
        Event::respond(2, Reply::Put),
        Event::invoke(3, Op::Get(b"k".to_vec())),
        Event::respond(3, Reply::Get(Some(b"never-written".to_vec()))),
    ]
}

fn run_wal(args: &[String]) {
    if args.iter().any(|a| a == "--render") {
        print!("{}", render_golden());
        return;
    }
    println!("simd={}", simd_available());
    let mut path = std::env::temp_dir();
    path.push(format!("michi-wal-selftest-{}.bin", std::process::id()));
    let bytes = path.to_string_lossy().into_owned();
    match selftest(bytes.as_bytes()) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_storage(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let ops = flag(args, "--ops", 500) as usize;
    let mut path = std::env::temp_dir();
    path.push(format!("michi-storage-selftest-{}.wal", std::process::id()));
    let bytes = path.to_string_lossy().into_owned();
    match selftest_replay(bytes.as_bytes(), seed, ops) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("storage selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_lsm(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let ops = flag(args, "--ops", 1200) as usize;
    let mut dir = std::env::temp_dir();
    dir.push(format!("michi-lsm-selftest-{}", std::process::id()));
    match selftest_lsm(&dir, seed, ops) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("lsm selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_bench(args: &[String]) {
    let sub = args.get(1).map(String::as_str).unwrap_or("");
    if sub == "sql" {
        let seed = flag(args, "--seed", 42);
        let report = selftest_sql_bench(seed);
        print!("{}", report.render());
        println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
        if !report.is_ok() {
            std::process::exit(1);
        }
        return;
    }
    if sub != "crash" {
        eprintln!("usage: michi bench crash [--seed <u64>] [--kills <u64>] | michi bench sql [--seed <u64>]");
        std::process::exit(2);
    }
    let seed = flag(args, "--seed", 42);
    let kills = flag(args, "--kills", 10_000) as usize;
    let mut dir = std::env::temp_dir();
    dir.push(format!("michi-crash-bench-{}", std::process::id()));
    let cfg = CrashBenchConfig {
        seed,
        kills,
        corruption_trials: 200,
    };
    match run_crash_bench(&dir, cfg) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("crash bench failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_txn(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    if args.iter().any(|a| a == "--verify") {
        let cases = flag(args, "--cases", 120) as usize;
        let report = verify_isolation_contrast(seed, cases);
        print!("{}", report.render());
        println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
        if !report.is_ok() {
            std::process::exit(1);
        }
        return;
    }
    let txns = flag(args, "--txns", 300) as usize;
    let mut path = std::env::temp_dir();
    if args.iter().any(|a| a == "--ssi") {
        path.push(format!("michi-ssi-selftest-{}.wal", std::process::id()));
        let bytes = path.to_string_lossy().into_owned();
        match selftest_ssi(bytes.as_bytes(), seed, txns) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("ssi selftest failed: {:?}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    path.push(format!("michi-txn-selftest-{}.wal", std::process::id()));
    let bytes = path.to_string_lossy().into_owned();
    match selftest_txn(bytes.as_bytes(), seed, txns) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("txn selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_shell(args: &[String]) {
    if args.iter().any(|a| a == "--pgwire-test") {
        match selftest_pgwire() {
            Ok(res) => {
                println!(
                    "pgwire_v3=ok columns={:?} rows={} tag={}",
                    res.columns,
                    res.rows.len(),
                    res.command_tag
                );
                println!("status: OK");
            }
            Err(error) => {
                eprintln!("pgwire test failed: {}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--sql-full") {
        match selftest_full_sql() {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("full sql selftest failed: {:?}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--demo") {
        let mut path = std::env::temp_dir();
        path.push(format!("michi-sql-demo-{}.wal", std::process::id()));
        let bytes = path.to_string_lossy().into_owned();
        match selftest_sql(bytes.as_bytes()) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("shell demo failed: {:?}", error);
                std::process::exit(1);
            }
        }
        return;
    }

    let db_path = flag_str(args, "--db");
    let mut session = match db_path {
        Some(path) => match Session::open(path.as_bytes()) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("failed to open {}: {:?}", path, err);
                std::process::exit(1);
            }
        },
        None => Session::in_memory(),
    };

    if let Some(script) = flag_str(args, "--eval") {
        match session.execute(&script) {
            Ok(outputs) => {
                for out in outputs {
                    println!("{}", out.render());
                }
            }
            Err(err) => {
                eprintln!("{}", err.render(&script));
                std::process::exit(1);
            }
        }
        return;
    }

    let stdin = io::stdin();
    let mut stdout = io::stdout();
    println!("Michi DB shell (SSI + WAL). Type .help or .exit");
    for line_res in stdin.lock().lines() {
        let prompt = if session.in_txn() {
            "\x1b[1;33mmichi(txn)>\x1b[0m "
        } else {
            "\x1b[1;36mmichi>\x1b[0m "
        };
        let _ = write!(stdout, "{}", prompt);
        let _ = stdout.flush();
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed == ".exit" || trimmed == ".quit" {
            break;
        }
        if trimmed == ".help" {
            println!("PUT 'k' 'v' | GET 'k' [AS OF ts] | DELETE 'k' | SELECT * FROM kv [AS OF ts] [WHERE ...] [ORDER BY key DESC] [LIMIT n] | EXPLAIN <stmt> | BEGIN | COMMIT | ROLLBACK | GC | STATS");
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix(".highlight ") {
            println!("{}", highlight_ansi(rest));
            continue;
        }
        match session.execute(trimmed) {
            Ok(outputs) => {
                for out in outputs {
                    println!("{}", out.render());
                }
            }
            Err(err) => {
                eprintln!("{}", err.render(trimmed));
            }
        }
    }
}

fn run_net() {
    match selftest_net() {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("net selftest failed: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_raft(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    if args.iter().any(|a| a == "--membership") {
        match selftest_membership(seed) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(violation) => {
                eprintln!("membership invariant violation: {:?}", violation);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--chaos") {
        let seeds = flag(args, "--seeds", 200) as usize;
        let cfg = ChaosConfig {
            base_seed: seed,
            seeds,
            ..ChaosConfig::default()
        };
        let report = run_chaos_suite(cfg);
        print!("{}", report.render());
        if let Some(bad) = report.failing_seed {
            eprintln!("failing_seed={}", bad);
        }
        println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
        if !report.is_ok() {
            std::process::exit(1);
        }
        return;
    }
    let mut path = std::env::temp_dir();
    path.push(format!("michi-raft-cli-{}.wal", std::process::id()));
    let bytes = path.to_string_lossy().into_owned();
    match selftest_raft(seed, bytes.as_bytes()) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(violation) => {
            eprintln!("raft invariant violation: {:?}", violation);
            std::process::exit(1);
        }
    }
}

fn run_chaos(args: &[String]) {
    let nodes = flag(args, "--nodes", 3) as usize;
    let seed = flag(args, "--seed", 42);
    match chaos::run_real_cluster_chaos(nodes, seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("real chaos failed: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_shard(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    if args.iter().any(|a| a == "--geo") {
        match selftest_geo(seed) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("geo selftest failed: {:?}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--txns") {
        match selftest_distributed_txns(seed) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("distributed txn selftest failed: {:?}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    let ops = flag(args, "--ops", 1000) as usize;
    match selftest_shard(seed, ops) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("shard selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_jit(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let exprs = flag(args, "--exprs", 100_000) as usize;
    match selftest_jit(seed, exprs) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("jit selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_htap(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match selftest_htap(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("htap selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_security(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match selftest_security(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("security selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn flag_str(args: &[String], name: &str) -> Option<String> {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == name {
            return Some(args[i + 1].clone());
        }
        i += 1;
    }
    None
}

fn flag(args: &[String], name: &str, default: u64) -> u64 {
    let mut i = 0;
    while i + 1 < args.len() {
        if args[i] == name {
            return match args[i + 1].parse::<u64>() {
                Ok(v) => v,
                Err(_) => {
                    eprintln!("invalid value for {}", name);
                    std::process::exit(2);
                }
            };
        }
        i += 1;
    }
    default
}
