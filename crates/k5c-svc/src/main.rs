//! `k5c-svc serve` and `k5c-svc admin`: see the crate's README.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(k5c_svc::admin::main(&args));
}
