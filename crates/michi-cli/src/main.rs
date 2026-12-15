use michi_sim::Sim;
use michi_storage::{run_crash_bench, selftest_lsm, selftest_replay, CrashBenchConfig};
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
        _ => {
            eprintln!(
                "usage: michi sim --seed <u64> --steps <u64> --nodes <u64> | michi verify [--seed <u64>] [--cases <u64>] [--render|--report|--demo] | michi wal [--render] | michi storage [--seed <u64>] [--ops <u64>] | michi lsm [--seed <u64>] [--ops <u64>] | michi bench crash [--seed <u64>] [--kills <u64>] | michi txn [--seed <u64>] [--txns <u64>]"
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
    if sub != "crash" {
        eprintln!("usage: michi bench crash [--seed <u64>] [--kills <u64>]");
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
