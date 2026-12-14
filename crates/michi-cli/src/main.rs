use michi_sim::Sim;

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
        _ => {
            eprintln!("usage: michi sim --seed <u64> --steps <u64> --nodes <u64>");
            std::process::exit(2);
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
