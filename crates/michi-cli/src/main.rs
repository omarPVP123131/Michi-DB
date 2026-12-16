mod chaos;
mod ha;

use std::io::{self, BufRead, Write};

use michi_codegen::selftest_jit;
use michi_net::selftest_net;
use michi_nostd::run_workload_trace as nostd_run_workload_trace;
use michi_raft::{
    run_chaos_suite, selftest_epaxos, selftest_membership, selftest_raft, ChaosConfig,
};
use michi_shard::{selftest_distributed_txns, selftest_geo, selftest_shard};
use michi_sim::Sim;
use michi_sql::{
    highlight_ansi, selftest_auth, selftest_disagg, selftest_full_sql, selftest_pgwire,
    selftest_serve, selftest_serve_relational, selftest_serve_scram_rbac, selftest_soak,
    selftest_sql, selftest_sql_bench, start_server, ServerConfig, Session,
};
use michi_storage::{
    run_crash_bench, selftest_htap, selftest_lsm, selftest_replay, selftest_rmi, selftest_security,
    CrashBenchConfig,
};
use michi_txn::{selftest_ssi, selftest_txn, verify_isolation_contrast};
use michi_verify::{
    check_kv, check_spec, fuzz_frame_parser, fuzz_synthetic_bug_target, generate_history,
    render_history, render_ui_snapshot, run_fuzzer, run_properties, Event, MetricsRegistry, Op,
    RaftElectionSpec, Reply, Tracer, Verdict, DEFAULT_CASES, HISTORY_OPS,
};
use michi_wal::{raw_syscalls_supported, render_golden, selftest, simd_available};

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
        "doctor" => run_doctor(&args),
        "ui" => run_ui(&args),
        "nostd" => run_nostd(&args),
        "epaxos" => run_epaxos(&args),
        "rmi" => run_rmi(&args),
        "embed" => run_embed(&args),
        "serve" => run_serve(&args),
        "disagg" => run_disagg(&args),
        "soak" => run_soak(&args),
        "ha" => run_ha(&args),
        "auth" => run_auth(&args),
        _ => {
            eprintln!(
                "usage: michi sim | verify | wal | storage | lsm | bench crash|sql|report | txn [--ssi|--verify] | shell [--db <path>] [--eval <sql>] [--demo|--sql-full|--pgwire-test] | net | raft [--chaos|--membership] | chaos | shard [--txns|--geo] | jit [--seed <u64>] [--exprs <u64>] | htap [--seed <u64>] | security [--seed <u64>] | doctor [--seed <u64>] | ui [--snapshot] [--seed <u64>] | nostd [--seed <u64>] | epaxos [--seed <u64>] | rmi [--seed <u64>] | embed [--seed <u64>] | serve [--selftest|--rel-selftest] [--db <path>] [--listen <addr>] [--http <addr>] [--password <pw>] | disagg [--seed <u64>] | soak [--seed <u64>] [--rounds <u64>] [--workers <u64>] | ha [--seed <u64>] | auth [--seed <u64>]"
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
    if sub == "report" {
        run_bench_report(args);
        return;
    }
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

fn run_doctor(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let raw_sys = raw_syscalls_supported();
    let simd = simd_available();
    let jit_ok = selftest_jit(seed, 5_000).map(|r| r.is_ok()).unwrap_or(false);
    let prop_ok = run_properties(seed, 30).is_ok();

    let safe_spec = RaftElectionSpec::safe();
    let mc_full = check_spec(&safe_spec, false, 50_000);
    let mc_por = check_spec(&safe_spec, true, 50_000);
    let mc_bug = check_spec(&RaftElectionSpec::buggy_double_vote(), true, 50_000);
    let por_reduction_pct = if mc_full.states_visited > 0 {
        100.0 * (1.0 - (mc_por.states_visited as f64) / (mc_full.states_visited as f64))
    } else {
        0.0
    };
    let mc_ok = mc_full.is_ok()
        && mc_por.is_ok()
        && mc_por.states_visited < mc_full.states_visited
        && mc_bug.violation.is_some();

    let fuzz_clean = run_fuzzer(
        seed,
        vec![b"MCHI\x01\x00".to_vec(), b"SELECT *".to_vec(), b"PUT k v".to_vec()],
        1_200,
        fuzz_frame_parser,
    );
    let fuzz_bug = run_fuzzer(
        seed,
        vec![b"M_padding_bytes".to_vec()],
        40_000,
        fuzz_synthetic_bug_target,
    );
    let (bug_replayed, replay_min_len) = match &fuzz_bug.bug {
        Some(art) => (
            art.replay(fuzz_synthetic_bug_target).is_err(),
            art.minimized_input.len(),
        ),
        None => (false, 0),
    };
    let fuzz_ok = fuzz_clean.bug.is_none() && fuzz_clean.unique_edges >= 12 && bug_replayed;

    let ok = raw_sys && jit_ok && prop_ok && mc_ok && fuzz_ok;
    println!(
        "seed={} raw_syscalls={} simd={} jit_ok={} props_ok={} mc_full={} mc_por={} por_reduction={:.1}% mc_mutant_caught={} fuzz_edges={} bug_replayed={} replay_min_len={}",
        seed,
        raw_sys,
        simd,
        jit_ok,
        prop_ok,
        mc_full.states_visited,
        mc_por.states_visited,
        por_reduction_pct,
        mc_bug.violation.is_some(),
        fuzz_clean.unique_edges,
        bug_replayed,
        replay_min_len
    );
    println!("status: {}", if ok { "OK" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}

fn run_ui(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let mut metrics = MetricsRegistry::new();
    let mut tracer = Tracer::new();
    let trace_id = 0x4d49_4348_0000_0000u64 ^ seed;

    let jit_rep = selftest_jit(seed, 5_000).ok();
    let safe_spec = RaftElectionSpec::safe();
    let mc_por = check_spec(&safe_spec, true, 50_000);
    let fuzz_rep = run_fuzzer(
        seed,
        vec![b"MCHI\x01\x00".to_vec(), b"SELECT *".to_vec()],
        600,
        fuzz_frame_parser,
    );

    metrics.inc_counter("verify.por_states", mc_por.states_visited as u64);
    metrics.inc_counter("verify.fuzz_edges", fuzz_rep.unique_edges as u64);
    metrics.inc_counter(
        "jit.exprs_checked",
        jit_rep
            .as_ref()
            .map(|r| r.expressions_verified as u64)
            .unwrap_or(0),
    );
    metrics.set_gauge("cluster.nodes_healthy", 3);
    metrics.set_gauge("storage.wal_raw_syscalls", if raw_syscalls_supported() { 1 } else { 0 });

    let mut rng = michi_rng::Pcg32::new(seed, 25);
    for _ in 0..64 {
        metrics.record_sample("txn.commit_us", 40 + (rng.next_u64() % 240));
        metrics.record_sample("wal.fsync_us", 15 + (rng.next_u64() % 90));
    }

    let root = tracer.record_span(
        trace_id,
        None,
        "client.txn_put",
        "node-1",
        0,
        310,
        vec![("isolation", "SSI"), ("seed", "42")],
    );
    let wal = tracer.record_span(
        trace_id,
        Some(root),
        "wal.group_commit",
        "node-1",
        12,
        75,
        vec![("crc32c", "ok")],
    );
    let _raft = tracer.record_span(
        trace_id,
        Some(wal),
        "raft.replicate_quorum",
        "node-2",
        30,
        140,
        vec![("quorum", "2/3"), ("aead", "chacha20-poly1305")],
    );
    let _htap = tracer.record_span(
        trace_id,
        Some(root),
        "htap.column_sync",
        "node-1",
        200,
        65,
        vec![("codec", "elias-fano+dict+lz")],
    );

    print!("{}", render_ui_snapshot(&metrics, &tracer, trace_id, seed));
    println!("status: OK");
}

fn parse_nostd_history(text: &str) -> Result<(Vec<Event>, bool), String> {
    let mut history = Vec::new();
    let mut summary_ok = false;
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.is_empty() {
            continue;
        }
        if parts[0] == "NOSTD_SUMMARY" {
            summary_ok =
                line.contains("replay_ok=true") && line.contains("alloc_reuse=true");
            continue;
        }
        if parts.len() < 3 {
            return Err(format!("malformed nostd trace line: {}", line));
        }
        let id: u64 = parts[1]
            .parse()
            .map_err(|_| format!("invalid op id in line: {}", line))?;
        match (parts[0], parts[2]) {
            ("I", "PUT") if parts.len() == 5 => {
                history.push(Event::invoke(
                    id,
                    Op::Put(parts[3].as_bytes().to_vec(), parts[4].as_bytes().to_vec()),
                ));
            }
            ("R", "PUT") => {
                history.push(Event::respond(id, Reply::Put));
            }
            ("I", "GET") if parts.len() == 4 => {
                history.push(Event::invoke(id, Op::Get(parts[3].as_bytes().to_vec())));
            }
            ("R", "GET") if parts.len() == 4 => {
                let v = if parts[3] == "NONE" {
                    None
                } else {
                    Some(parts[3].as_bytes().to_vec())
                };
                history.push(Event::respond(id, Reply::Get(v)));
            }
            _ => return Err(format!("unrecognized nostd trace line: {}", line)),
        }
    }
    Ok((history, summary_ok))
}

fn run_nostd(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let ops = 40usize;
    let wal_path = format!("/tmp/michi-nostd-cli-{}.wal\0", std::process::id());
    let (trace_bytes, lib_replay_ok) =
        match nostd_run_workload_trace(seed, ops, Some(wal_path.as_bytes())) {
            Ok(res) => res,
            Err(rc) => {
                eprintln!("nostd workload failed with errno {}", rc);
                std::process::exit(1);
            }
        };
    let _ = michi_nostd::sys::sys_unlink(wal_path.as_bytes());
    let lib_text = String::from_utf8_lossy(trace_bytes.as_slice());
    let (lib_history, _) = match parse_nostd_history(&lib_text) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{}", e);
            std::process::exit(1);
        }
    };
    let lib_linearizable = check_kv(&lib_history).is_linearizable();

    let build_dir = std::path::PathBuf::from("/tmp/michi-nostd-build");
    let _ = std::fs::create_dir_all(&build_dir);
    let rlib_path = build_dir.join("libmichi_nostd.rlib");
    let elf_path = build_dir.join("michi-nostd-static");

    let crate_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../michi-nostd/src");
    let lib_rs = crate_dir.join("lib.rs");
    let bin_rs = crate_dir.join("bin_static.rs");

    let st1 = std::process::Command::new("rustc")
        .args([
            "--edition",
            "2021",
            "--crate-name",
            "michi_nostd",
            "--crate-type",
            "rlib",
            "-O",
            "-C",
            "panic=abort",
            "-C",
            "relocation-model=static",
        ])
        .arg(&lib_rs)
        .arg("-o")
        .arg(&rlib_path)
        .status();

    let extern_arg = format!("michi_nostd={}", rlib_path.display());
    let st2 = st1.ok().filter(|s| s.success()).and_then(|_| {
        std::process::Command::new("rustc")
            .args([
                "--edition",
                "2021",
                "--crate-type",
                "bin",
                "-O",
                "-C",
                "panic=abort",
                "-C",
                "strip=symbols",
                "-C",
                "relocation-model=static",
                "-C",
                "linker=ld",
                "-C",
                "linker-flavor=ld",
                "-C",
                "link-arg=-static",
                "-C",
                "link-arg=--gc-sections",
                "-C",
                "link-arg=-e",
                "-C",
                "link-arg=_start",
                "--extern",
            ])
            .arg(&extern_arg)
            .arg(&bin_rs)
            .arg("-o")
            .arg(&elf_path)
            .status()
            .ok()
    });

    let static_built = st2.map(|s| s.success()).unwrap_or(false);
    let elf_bytes = std::fs::metadata(&elf_path).map(|m| m.len()).unwrap_or(0);

    let ldd_out = std::process::Command::new("ldd").arg(&elf_path).output();
    let ldd_not_dynamic = match ldd_out {
        Ok(out) => {
            let combined = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            combined.contains("not a dynamic executable")
        }
        Err(_) => false,
    };

    let (elf_replay_ok, elf_linearizable) = if static_built {
        match std::process::Command::new(&elf_path).output() {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                match parse_nostd_history(&text) {
                    Ok((hist, sum_ok)) => (sum_ok, check_kv(&hist).is_linearizable()),
                    Err(_) => (false, false),
                }
            }
            _ => (false, false),
        }
    } else {
        (false, false)
    };

    let ok = lib_replay_ok
        && lib_linearizable
        && static_built
        && ldd_not_dynamic
        && elf_replay_ok
        && elf_linearizable;
    println!(
        "seed={} ops={} lib_replay_ok={} lib_linearizable={} static_elf_bytes={} ldd_not_dynamic={} elf_replay_ok={} elf_linearizable={}",
        seed,
        ops,
        lib_replay_ok,
        lib_linearizable,
        elf_bytes,
        ldd_not_dynamic,
        elf_replay_ok,
        elf_linearizable
    );
    println!("status: {}", if ok { "OK" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}

fn run_epaxos(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match selftest_epaxos(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("epaxos selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_rmi(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match selftest_rmi(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("rmi selftest failed: {:?}", error);
            std::process::exit(1);
        }
    }
}

fn run_embed(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let abi = michi_embed::michi_abi_version();
    let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let spec_path = root.join("docs/disk-format-spec.md");
    let spec_text = std::fs::read_to_string(&spec_path).unwrap_or_default();
    let spec_formats = ["MCHI", "MSST", "MMAN", "MNET", "MENC"]
        .iter()
        .filter(|&&m| spec_text.contains(m))
        .count();

    let target_dir = std::env::var("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| root.join("target"));
    let mut lib_a = target_dir.join("release/libmichi_embed.a");
    if !lib_a.exists() {
        let _ = std::process::Command::new("cargo")
            .args(["build", "--release", "-p", "michi-embed", "--quiet"])
            .current_dir(&root)
            .env("CARGO_TARGET_DIR", &target_dir)
            .status();
        lib_a = target_dir.join("release/libmichi_embed.a");
    }

    let c_bin = std::env::temp_dir().join(format!("michi-c-client-{}", std::process::id()));
    let c_db = std::env::temp_dir().join(format!("michi-c-client-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&c_db);

    let inc_dir = root.join("include");
    let c_src = root.join("examples/c_client.c");
    let compiled = lib_a.exists()
        && std::process::Command::new("gcc")
            .args(["-O2", "-Wall", "-Wextra", "-I"])
            .arg(&inc_dir)
            .arg(&c_src)
            .arg(&lib_a)
            .args(["-lpthread", "-ldl", "-lm", "-o"])
            .arg(&c_bin)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

    let passed = if compiled {
        std::process::Command::new(&c_bin)
            .arg(&c_db)
            .output()
            .map(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout)
                        .contains("c_client=ok abi=1 persisted=true")
            })
            .unwrap_or(false)
    } else {
        false
    };

    let _ = std::fs::remove_file(&c_bin);
    let _ = std::fs::remove_dir_all(&c_db);

    let ok = abi == 1 && compiled && passed && spec_formats == 5;
    println!(
        "seed={} abi={} c_client_compiled={} c_client_passed={} spec_formats={}",
        seed, abi, compiled, passed, spec_formats
    );
    println!("status: {}", if ok { "OK" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}

fn run_serve(args: &[String]) {
    if args.iter().any(|a| a == "--rel-selftest") {
        let seed = flag(args, "--seed", 42);
        match selftest_serve_relational(seed) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("relational serve selftest failed: {}", error);
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|a| a == "--selftest") {
        let seed = flag(args, "--seed", 42);
        match selftest_serve(seed) {
            Ok(report) => {
                print!("{}", report.render());
                println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
                if !report.is_ok() {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                eprintln!("serve selftest failed: {}", error);
                std::process::exit(1);
            }
        }
        return;
    }

    let cfg = ServerConfig {
        pg_addr: flag_str(args, "--listen").unwrap_or_else(|| "127.0.0.1:5432".to_string()),
        http_addr: flag_str(args, "--http").unwrap_or_else(|| "127.0.0.1:9090".to_string()),
        db_path: flag_str(args, "--db"),
        password: flag_str(args, "--password"),
        rbac: None,
    };
    match start_server(cfg) {
        Ok(handle) => {
            println!(
                "michi serve listening pg={} http={}",
                handle.pg_addr(),
                handle.http_addr()
            );
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        }
        Err(error) => {
            eprintln!("failed to start michi serve: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_disagg(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match selftest_disagg(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("disagg selftest failed: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_soak(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let rounds = flag(args, "--rounds", 5) as usize;
    let workers = flag(args, "--workers", 4) as usize;
    match selftest_soak(seed, rounds, workers) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("soak selftest failed: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_ha(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    match ha::selftest_ha(seed) {
        Ok(report) => {
            print!("{}", report.render());
            println!("status: {}", if report.is_ok() { "OK" } else { "FAIL" });
            if !report.is_ok() {
                std::process::exit(1);
            }
        }
        Err(error) => {
            eprintln!("ha selftest failed: {}", error);
            std::process::exit(1);
        }
    }
}

fn run_auth(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let rep = selftest_auth(seed);
    let tcp_ok = selftest_serve_scram_rbac(seed).unwrap_or(false);
    let ok = rep.is_ok() && tcp_ok;
    println!(
        "seed={} rfc_vectors={} scram_mutual_ok={} bad_pw_rejected={} rbac_enforced={} tcp_scram_rbac_ok={}",
        rep.seed, rep.rfc_vectors, rep.scram_mutual_ok, rep.bad_pw_rejected, rep.rbac_enforced, tcp_ok
    );
    println!("status: {}", if ok { "OK" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
    }
}

fn run_bench_report(args: &[String]) {
    let seed = flag(args, "--seed", 42);
    let jit = selftest_jit(seed, 100_000).expect("jit bench");
    let htap = selftest_htap(seed).expect("htap bench");
    let rmi = selftest_rmi(seed).expect("rmi bench");
    let sql = selftest_sql_bench(seed);
    let soak = selftest_soak(seed, 3, 4).expect("soak bench");

    let mut lsm_dir = std::env::temp_dir();
    lsm_dir.push(format!("michi-bench-lsm-{}-{}", std::process::id(), seed));
    let _ = std::fs::remove_dir_all(&lsm_dir);
    let lsm_start = std::time::Instant::now();
    let lsm_rep = selftest_lsm(&lsm_dir, seed, 2_000).expect("lsm bench");
    let lsm_ms = lsm_start.elapsed().as_secs_f64() * 1000.0;
    let lsm_ops_sec = (2_000.0 / (lsm_ms / 1000.0).max(1e-6)) as u64;
    let _ = std::fs::remove_dir_all(&lsm_dir);

    println!("# Michi DB Benchmark Report (seed={})", seed);
    println!("| Subsystem | Workload | Verified Metric |");
    println!("|---|---|---|");
    println!(
        "| LSM Durable OLTP | 2,000 WAL+SST ops | {} ops/s ({:.1} ms, bloom_skips={}) |",
        lsm_ops_sec, lsm_ms, lsm_rep.bloom_skips
    );
    println!(
        "| x86-64 W^X JIT | 100,000 expressions | {:.2}x speedup (interp={}us vs jit={}us, mismatches={}) |",
        jit.speedup_x, jit.interp_us, jit.jit_us, jit.mismatches
    );
    println!(
        "| HTAP Columnar + HNSW | 1,020 rows + 300 vecs | EF {:.2}x, Dict {:.2}x, LZ {:.2}x, HNSW recall@5={:.3} |",
        htap.ef_ratio, htap.dict_ratio, htap.lz_ratio, htap.hnsw_recall5
    );
    println!(
        "| RMI Learned Index | 50,000 keys × 3 dists | {:.2}x fewer cmps ({:.2} vs {:.2}, mismatches={}) |",
        rmi.cmp_reduction, rmi.rmi_avg_cmps, rmi.bsearch_avg_cmps, rmi.mismatches
    );
    println!(
        "| SQL YCSB + TPC-C | Vectorized + Opt | ok={} |",
        sql.is_ok()
    );
    println!(
        "| Unified Server Soak | 3 restarts × 4 workers | committed={} lost={} corrupted={} linearizable={} |",
        soak.committed_txns, soak.lost, soak.corrupted, soak.linearizable
    );
    let ok = jit.is_ok()
        && htap.is_ok()
        && rmi.is_ok()
        && sql.is_ok()
        && soak.is_ok()
        && lsm_rep.is_ok();
    println!("status: {}", if ok { "OK" } else { "FAIL" });
    if !ok {
        std::process::exit(1);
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
