//! `16x16` perceptual tile-hash settlement detector and dirty-grid generator.

/// Grid dimension (`16 x 16 = 256` tiles).
pub const TILE_GRID_DIM: usize = 16;

/// Total number of tiles in the perceptual grid.
pub const TOTAL_TILES: usize = TILE_GRID_DIM * TILE_GRID_DIM;

/// Configuration for perceptual post-action UI settlement detection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettlementConfig {
    /// Consecutive low-delta frames required to declare UI settled (default `2`, ~66 ms at 30 fps).
    pub stable_frames_required: u8,
    /// Maximum dirty tile count tolerated as settled (default `1`, ignoring a blinking text caret).
    pub max_ignored_dirty_tiles: u16,
    /// Dirty tile fraction that indicates a major transition / modal dialog (`>= 0.35`).
    pub major_transition_ratio: f32,
    /// Maximum settlement wait cap in milliseconds (`1500` ms).
    pub max_wait_ms: u32,
}

impl Default for SettlementConfig {
    fn default() -> Self {
        Self {
            stable_frames_required: 2,
            max_ignored_dirty_tiles: 1,
            major_transition_ratio: 0.35,
            max_wait_ms: 1_500,
        }
    }
}

/// Result of comparing a new frame against the previous frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameDiffReport {
    /// 256-bit dirty-tile bitmask (`SkyLink v1` `dirty_grid_256bit`).
    pub dirty_grid_256bit: [u8; 32],
    /// Number of tiles that changed (`0..=256`).
    pub dirty_tiles: u16,
    /// Number of dirty tiles outside persistently animated regions (video/ticker/ad banners).
    pub novel_dirty_tiles: u16,
    /// Fraction of tiles that changed (`0.0..=1.0`).
    pub dirty_ratio: f32,
    /// `true` if `dirty_ratio >= config.major_transition_ratio` (e.g. unexpected modal/window switch).
    pub is_major_transition: bool,
    /// `true` once `stable_frames_required` consecutive frames are within tolerance.
    pub settled: bool,
}

impl FrameDiffReport {
    /// Returns `true` when every changed tile falls inside a persistently animated region and
    /// `ax_unchanged` is `true`, allowing busy-screen frame upload suppression.
    pub const fn should_suppress_busy_upload(&self, ax_unchanged: bool) -> bool {
        ax_unchanged && self.dirty_tiles > 0 && self.novel_dirty_tiles == 0
    }
}

/// Computes `16x16` tile hashes over RGBA frames, detects visual settlement, and tracks
/// persistently animated regions for busy-screen frame throttling.
#[derive(Debug, Clone)]
pub struct SettlementDetector {
    config: SettlementConfig,
    prev_hashes: Option<[u64; TOTAL_TILES]>,
    tile_change_streak: [u8; TOTAL_TILES],
    consecutive_stable: u8,
}

impl Default for SettlementDetector {
    fn default() -> Self {
        Self::new(SettlementConfig::default())
    }
}

impl SettlementDetector {
    /// Creates a new settlement detector with `config`.
    pub const fn new(config: SettlementConfig) -> Self {
        Self {
            config,
            prev_hashes: None,
            tile_change_streak: [0u8; TOTAL_TILES],
            consecutive_stable: 0,
        }
    }

    /// Resets stability counters (call at the start of a new post-action wait).
    pub const fn reset_wait(&mut self) {
        self.consecutive_stable = 0;
    }

    /// Processes an RGBA8 frame (`rgba.len() == width * height * 4`) and returns its diff report.
    #[allow(clippy::cast_precision_loss)]
    pub fn push_rgba_frame(&mut self, width: usize, height: usize, rgba: &[u8]) -> FrameDiffReport {
        let hashes = compute_tile_hashes_rgba(width, height, rgba);
        let Some(prev) = self.prev_hashes else {
            self.prev_hashes = Some(hashes);
            self.tile_change_streak = [0u8; TOTAL_TILES];
            self.consecutive_stable = 0;
            let all = u16::try_from(TOTAL_TILES).unwrap_or(256);
            return FrameDiffReport {
                dirty_grid_256bit: [0xFF; 32],
                dirty_tiles: all,
                novel_dirty_tiles: all,
                dirty_ratio: 1.0,
                is_major_transition: true,
                settled: false,
            };
        };

        let mut dirty_grid = [0u8; 32];
        let mut dirty_tiles: u16 = 0;
        let mut novel_dirty_tiles: u16 = 0;
        for (idx, (&curr, &old)) in hashes.iter().zip(prev.iter()).enumerate() {
            if curr == old {
                self.tile_change_streak[idx] = 0;
            } else {
                dirty_grid[idx / 8] |= 1 << (idx % 8);
                dirty_tiles += 1;
                let prev_streak = self.tile_change_streak[idx];
                self.tile_change_streak[idx] = prev_streak.saturating_add(1);
                // Tiles changing on 3+ consecutive frames belong to persistent animations (video/ticker).
                if prev_streak < 2 {
                    novel_dirty_tiles += 1;
                }
            }
        }
        self.prev_hashes = Some(hashes);

        let dirty_ratio = f32::from(dirty_tiles) / TOTAL_TILES as f32;
        if novel_dirty_tiles <= self.config.max_ignored_dirty_tiles {
            self.consecutive_stable = self.consecutive_stable.saturating_add(1);
        } else {
            self.consecutive_stable = 0;
        }

        FrameDiffReport {
            dirty_grid_256bit: dirty_grid,
            dirty_tiles,
            novel_dirty_tiles,
            dirty_ratio,
            is_major_transition: dirty_ratio >= self.config.major_transition_ratio,
            settled: self.consecutive_stable >= self.config.stable_frames_required,
        }
    }
}

// Exclusive edge i is ceil((i + 1) * size / 16). Split the product to
// avoid overflow, including on narrow targets with very long rows.
fn tile_ends(size: usize) -> [usize; TILE_GRID_DIM] {
    let whole = size / TILE_GRID_DIM;
    let remainder = size % TILE_GRID_DIM;
    std::array::from_fn(|i| {
        let n = i + 1;
        n * whole + (n * remainder).div_ceil(TILE_GRID_DIM)
    })
}

/// Computes FNV-1a hashes of six-bit luma samples for each tile in the grid.
fn compute_tile_hashes_rgba(width: usize, height: usize, rgba: &[u8]) -> [u64; TOTAL_TILES] {
    let mut hashes = [0xcbf2_9ce4_8422_2325_u64; TOTAL_TILES];
    if width == 0 || height == 0 || rgba.len() < width.saturating_mul(height).saturating_mul(4) {
        return hashes;
    }

    let stride = width * 4;
    let column_ends = tile_ends(width).map(|x| x * 4);
    let step_bytes = (width / 512).max(1) * 4;
    let step_y = (height / 512).max(1);
    // Carry the global sample positions across uneven tile boundaries.
    let mut y = 0;
    for (tiles, bottom) in hashes
        .chunks_exact_mut(TILE_GRID_DIM)
        .zip(tile_ends(height))
    {
        while y < bottom {
            let row = &rgba[y * stride..(y + 1) * stride];
            let mut px = 0;
            for (tile, &end) in tiles.iter_mut().zip(&column_ends) {
                let mut hash = *tile;
                while px < end {
                    let r = u32::from(row[px]);
                    let g = u32::from(row[px + 1]);
                    let b = u32::from(row[px + 2]);
                    let luma = u64::from((r * 77 + g * 150 + b * 29) >> 10);
                    hash = (hash ^ luma).wrapping_mul(0x0000_0100_0000_01b3);
                    px += step_bytes;
                }
                *tile = hash;
            }
            y += step_y;
        }
    }
    hashes
}
