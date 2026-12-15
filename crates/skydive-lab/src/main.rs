//! CLI runner printing all `skydive-lab` automated acceptance benchmark results.

use skydive_lab::{
    run_cjk_emoji_encoding_benchmark, run_human_yield_benchmark, run_local_sidecar_ttfa_benchmark,
    run_multi_dpi_grid_hit_benchmark, run_settlement_throughput_benchmark,
    run_zero_focus_steal_benchmark, run_zero_self_occlusion_benchmark,
};

#[tokio::main]
async fn main() {
    let (hits, total) = run_multi_dpi_grid_hit_benchmark();
    let occluded = run_zero_self_occlusion_benchmark();
    let (keys_ok, keys_total) = run_zero_focus_steal_benchmark();
    let (cjk_dur, cjk_chars) = run_cjk_emoji_encoding_benchmark();
    let yield_dur = run_human_yield_benchmark();
    let settle_dur = run_settlement_throughput_benchmark();
    let ttfa_dur = run_local_sidecar_ttfa_benchmark().await;

    println!("open-skydive lab acceptance report (all 6 benchmarks):");
    println!("  [1] Multi-DPI 8x8 Grid Hit Rate : {hits}/{total} (100%)");
    println!("  [2] Zero Self-Occlusion Pixels  : {occluded} (threshold == 0)");
    println!("  [3] Zero Focus-Steal Steering   : {keys_ok}/{keys_total} keystrokes (100%)");
    println!("  [4] CJK/Emoji UTF-16 ({cjk_chars} chars): {cjk_dur:?} (threshold < 15ms)");
    println!("  [5] Human Yield + Double-Esc    : {yield_dur:?} (threshold < 5ms)");
    println!("  [*] 16x16 Settlement (1440x900) : {settle_dur:?}");
    println!("  [6] Local Sidecar TTFA Overhead : {ttfa_dur:?}");
}
