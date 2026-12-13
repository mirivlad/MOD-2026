use mod2026::{Edge, Params, step};
fn main() {
    println!("MOD-2026 H0: illustrative prototype, not historical MOD-2");
    let mut activity = vec![0.0; 3];
    let edges = [
        Edge {
            from: 0,
            to: 1,
            weight: 0.8,
        },
        Edge {
            from: 1,
            to: 2,
            weight: 0.6,
        },
    ];
    let p = Params {
        retention: 0.5,
        boost: 0.2,
        inhibition: 0.5,
    };
    for tick in 1..=8 {
        let result = step(
            &activity,
            &[if tick == 1 { 0.8 } else { 0.0 }, 0.0, 0.0],
            &edges,
            p,
        )
        .expect("valid demo parameters");
        println!(
            "tick={tick} winner={:?} activity={:.4?}",
            result.winner, result.activity
        );
        activity = result.activity;
    }
}
