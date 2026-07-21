//! Cellular automaton simulation for the game_of_life example.
//!
//! A grid of small-integer cell states advances in discrete generations,
//! each cell's next state a function of its current state and its eight
//! surrounding neighbors (the Moore neighborhood).
//!
//! The [`Rule`] trait is the extension point. Three families live here:
//!
//! - [`LifeLike`] — two-state totalistic rules parsed from B/S notation:
//!   Conway's Game of Life is `B3/S23`, and any rulestring from LifeWiki
//!   or Golly works.
//! - [`Generations`] — life-like rules whose dead cells decay through
//!   intermediate "dying" states (Brian's Brain, Star Wars).
//! - [`Wireworld`] — a four-state circuit automaton, proof the trait is
//!   not limited to totalistic rules.

/// A cellular automaton transition rule.
///
/// Implementations map a cell's current state and its Moore neighborhood to
/// the cell's next state. Rules that use a smaller neighborhood (e.g. von
/// Neumann) simply ignore the corner entries.
pub trait Rule {
    /// The number of distinct cell states this rule produces, so display
    /// code can size its palette. States are `0..states()`, with `0`
    /// conventionally meaning "dead"/"empty".
    fn states(&self) -> u8;

    /// Computes the next state of a cell.
    ///
    /// `neighbors` holds the eight surrounding states in row-major order:
    /// NW, N, NE, W, E, SW, S, SE. Cells beyond a [`Boundary::Dead`] edge
    /// are reported as `0`.
    fn transition(&self, cell: u8, neighbors: [u8; 8]) -> u8;
}

/// How a [`CellGrid`] treats neighbors beyond its edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Boundary {
    /// Opposite edges are adjacent (a torus). Gliders leaving one side
    /// re-enter on the other. The default.
    #[default]
    Wrap,
    /// Cells beyond the edge are permanently state `0`.
    Dead,
}

/// A rectangular grid of cell states, double-buffered for stepping.
///
/// States are `u8` so a single grid serves every [`Rule`] family. The grid
/// is the simulation state only — it knows nothing about rendering.
#[derive(Debug, Clone)]
pub struct CellGrid {
    width: usize,
    height: usize,
    cells: Vec<u8>,
    scratch: Vec<u8>,
    boundary: Boundary,
}

impl CellGrid {
    /// Creates a grid of the given dimensions, all cells `0`, with
    /// [`Boundary::Wrap`]. A zero-sized grid is valid and inert.
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            width,
            height,
            cells: vec![0; width * height],
            scratch: vec![0; width * height],
            boundary: Boundary::Wrap,
        }
    }

    /// Changes the edge behavior in place.
    pub fn set_boundary(&mut self, boundary: Boundary) {
        self.boundary = boundary;
    }

    /// The current edge behavior.
    pub fn boundary(&self) -> Boundary {
        self.boundary
    }

    /// Grid width in cells.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Grid height in cells.
    pub fn height(&self) -> usize {
        self.height
    }

    /// The cell states in row-major order, for rendering iteration.
    pub fn cells(&self) -> &[u8] {
        &self.cells
    }

    /// The state at `(x, y)`, or `None` if out of bounds.
    pub fn get(&self, x: usize, y: usize) -> Option<u8> {
        (x < self.width && y < self.height).then(|| self.cells[y * self.width + x])
    }

    /// Sets the state at `(x, y)`. Returns `false` (without writing) if the
    /// coordinates are out of bounds.
    pub fn set(&mut self, x: usize, y: usize, state: u8) -> bool {
        if x < self.width && y < self.height {
            self.cells[y * self.width + x] = state;
            true
        } else {
            false
        }
    }

    /// Sets every cell to `0`.
    pub fn clear(&mut self) {
        self.cells.fill(0);
    }

    /// Seeds every cell from a function of its coordinates.
    pub fn fill_with(&mut self, mut state: impl FnMut(usize, usize) -> u8) {
        for y in 0..self.height {
            for x in 0..self.width {
                self.cells[y * self.width + x] = state(x, y);
            }
        }
    }

    /// The number of cells in a non-zero state.
    pub fn population(&self) -> usize {
        self.cells.iter().filter(|&&c| c != 0).count()
    }

    /// Advances the grid one generation under `rule`.
    ///
    /// Every cell transitions simultaneously: all reads see the previous
    /// generation (double-buffered internally, no allocation per step).
    pub fn step<R: Rule + ?Sized>(&mut self, rule: &R) {
        for y in 0..self.height {
            for x in 0..self.width {
                let idx = y * self.width + x;
                self.scratch[idx] = rule.transition(self.cells[idx], self.neighbors(x, y));
            }
        }
        std::mem::swap(&mut self.cells, &mut self.scratch);
    }

    /// Gathers the Moore neighborhood of `(x, y)` honoring the boundary.
    fn neighbors(&self, x: usize, y: usize) -> [u8; 8] {
        let mut out = [0u8; 8];
        let mut i = 0;
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                if dx == 0 && dy == 0 {
                    continue;
                }
                out[i] = self.neighbor_state(x as i32 + dx, y as i32 + dy);
                i += 1;
            }
        }
        out
    }

    /// The state at signed coordinates, resolving the boundary behavior.
    fn neighbor_state(&self, x: i32, y: i32) -> u8 {
        let (w, h) = (self.width as i32, self.height as i32);
        match self.boundary {
            Boundary::Wrap => {
                let x = x.rem_euclid(w) as usize;
                let y = y.rem_euclid(h) as usize;
                self.cells[y * self.width + x]
            }
            Boundary::Dead => {
                if x < 0 || y < 0 || x >= w || y >= h {
                    0
                } else {
                    self.cells[y as usize * self.width + x as usize]
                }
            }
        }
    }
}

/// Builds a bitmask with one bit set per neighbor count in `counts`.
/// Counts above 8 are impossible in a Moore neighborhood and are ignored.
fn count_mask(counts: &[u8]) -> u16 {
    counts
        .iter()
        .filter(|&&c| c <= 8)
        .fold(0, |mask, &c| mask | (1 << c))
}

/// The number of neighbors in state `1` — the "alive"/"firing" state that
/// totalistic rules count.
fn live_count(neighbors: [u8; 8]) -> u8 {
    neighbors.iter().filter(|&&n| n == 1).count() as u8
}

/// An error from parsing a B/S rulestring.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParseRuleError {
    /// The string does not have the shape `B<digits>/S<digits>`.
    MalformedRulestring,
    /// A neighbor count outside `0..=8` appeared (e.g. `B9/S23`).
    CountOutOfRange(char),
}

impl std::fmt::Display for ParseRuleError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedRulestring => {
                write!(
                    f,
                    "rulestring must have the form B<digits>/S<digits>, like B3/S23"
                )
            }
            Self::CountOutOfRange(c) => {
                write!(
                    f,
                    "neighbor count '{c}' is out of range; a cell has at most 8 neighbors"
                )
            }
        }
    }
}

impl std::error::Error for ParseRuleError {}

/// A two-state totalistic rule in B/S ("birth/survival") notation.
///
/// A dead cell becomes alive when its live-neighbor count is in the birth
/// set; a live cell stays alive when its count is in the survival set.
/// Conway's Game of Life is `B3/S23`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LifeLike {
    /// Bitmask over neighbor counts 0–8 that create a live cell.
    birth: u16,
    /// Bitmask over neighbor counts 0–8 that keep a cell alive.
    survival: u16,
}

impl LifeLike {
    /// Builds a rule from explicit birth and survival neighbor counts.
    /// Counts above 8 are ignored.
    pub fn new(birth: &[u8], survival: &[u8]) -> Self {
        Self {
            birth: count_mask(birth),
            survival: count_mask(survival),
        }
    }

    /// Parses a rulestring like `"B3/S23"` (case-insensitive). The digit
    /// runs may be empty, as in Seeds' `"B2/S"`.
    pub fn from_rulestring(s: &str) -> Result<Self, ParseRuleError> {
        let (birth_part, survival_part) = s
            .trim()
            .split_once('/')
            .ok_or(ParseRuleError::MalformedRulestring)?;

        let digits = |part: &str, prefix: char| -> Result<u16, ParseRuleError> {
            let body = part
                .strip_prefix(prefix)
                .or_else(|| part.strip_prefix(prefix.to_ascii_uppercase()))
                .ok_or(ParseRuleError::MalformedRulestring)?;
            body.chars().try_fold(0u16, |mask, c| match c.to_digit(10) {
                Some(d) if d <= 8 => Ok(mask | (1 << d)),
                _ => Err(ParseRuleError::CountOutOfRange(c)),
            })
        };

        Ok(Self {
            birth: digits(birth_part, 'b')?,
            survival: digits(survival_part, 's')?,
        })
    }
}

impl Rule for LifeLike {
    fn states(&self) -> u8 {
        2
    }

    fn transition(&self, cell: u8, neighbors: [u8; 8]) -> u8 {
        let bit = 1u16 << live_count(neighbors);
        let mask = if cell == 0 { self.birth } else { self.survival };
        u8::from(mask & bit != 0)
    }
}

/// A life-like rule whose dead cells decay through "dying" states.
///
/// State `1` is alive; states `2..states` are dying and count as dead for
/// the rule, incrementing each generation until they wrap to `0`. Only
/// state-`0` cells can be born, and only alive neighbors are counted. The
/// dying trail is what gives Brian's Brain (`B2/S/3`) its characteristic
/// look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generations {
    rule: LifeLike,
    states: u8,
}

impl Generations {
    /// Builds a Generations rule from birth/survival counts and a total
    /// state count. `states` is clamped to at least 3 (below that there are
    /// no dying states and [`LifeLike`] is the right type).
    pub fn new(birth: &[u8], survival: &[u8], states: u8) -> Self {
        Self {
            rule: LifeLike::new(birth, survival),
            states: states.max(3),
        }
    }
}

impl Rule for Generations {
    fn states(&self) -> u8 {
        self.states
    }

    fn transition(&self, cell: u8, neighbors: [u8; 8]) -> u8 {
        match cell {
            0 | 1 => match self.rule.transition(cell, neighbors) {
                1 => 1,
                // A live cell that fails survival starts dying; a dead cell
                // that fails birth stays dead.
                _ if cell == 1 => 2,
                _ => 0,
            },
            dying => {
                let next = dying + 1;
                if next < self.states { next } else { 0 }
            }
        }
    }
}

/// Wireworld — a four-state automaton that simulates digital circuits.
///
/// Electron heads move along conductor paths, followed by their tails.
/// A conductor fires (becomes a head) when exactly one or two of its
/// neighbors are heads, which is what makes diodes and logic gates
/// possible. Not a totalistic rule: cell identity matters, demonstrating
/// the generality of the [`Rule`] trait.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wireworld;

impl Wireworld {
    /// Empty background; never changes.
    pub const EMPTY: u8 = 0;
    /// Electron head; becomes a tail next generation.
    pub const HEAD: u8 = 1;
    /// Electron tail; becomes a conductor next generation.
    pub const TAIL: u8 = 2;
    /// Conductor; becomes a head when 1 or 2 neighbors are heads.
    pub const CONDUCTOR: u8 = 3;
}

impl Rule for Wireworld {
    fn states(&self) -> u8 {
        4
    }

    fn transition(&self, cell: u8, neighbors: [u8; 8]) -> u8 {
        match cell {
            Self::HEAD => Self::TAIL,
            Self::TAIL => Self::CONDUCTOR,
            Self::CONDUCTOR => {
                let heads = neighbors.iter().filter(|&&n| n == Self::HEAD).count();
                if heads == 1 || heads == 2 {
                    Self::HEAD
                } else {
                    Self::CONDUCTOR
                }
            }
            _ => Self::EMPTY,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conway() -> LifeLike {
        LifeLike::from_rulestring("B3/S23").expect("valid rulestring")
    }

    /// Stamps `pattern` cells (as `(x, y)` offsets from `origin`) into a
    /// fresh grid, alive.
    fn grid_with(
        width: usize,
        height: usize,
        origin: (usize, usize),
        pattern: &[(usize, usize)],
    ) -> CellGrid {
        let mut grid = CellGrid::new(width, height);
        for &(x, y) in pattern {
            assert!(grid.set(origin.0 + x, origin.1 + y, 1));
        }
        grid
    }

    /// The set of live-cell coordinates, for whole-pattern assertions.
    fn live_cells(grid: &CellGrid) -> Vec<(usize, usize)> {
        let mut live: Vec<_> = (0..grid.height())
            .flat_map(|y| (0..grid.width()).map(move |x| (x, y)))
            .filter(|&(x, y)| grid.get(x, y) == Some(1))
            .collect();
        live.sort_unstable();
        live
    }

    const GLIDER: [(usize, usize); 5] = [(1, 0), (2, 1), (0, 2), (1, 2), (2, 2)];

    #[test]
    fn blinker_oscillates_with_period_two() {
        let mut grid = grid_with(5, 5, (1, 2), &[(0, 0), (1, 0), (2, 0)]);
        let horizontal = live_cells(&grid);

        grid.step(&conway());
        assert_eq!(live_cells(&grid), vec![(2, 1), (2, 2), (2, 3)]);

        grid.step(&conway());
        assert_eq!(live_cells(&grid), horizontal);
    }

    #[test]
    fn block_is_a_still_life() {
        let mut grid = grid_with(4, 4, (1, 1), &[(0, 0), (1, 0), (0, 1), (1, 1)]);
        let block = live_cells(&grid);
        for _ in 0..5 {
            grid.step(&conway());
        }
        assert_eq!(live_cells(&grid), block);
    }

    #[test]
    fn glider_translates_one_cell_diagonally_every_four_generations() {
        let mut grid = grid_with(10, 10, (1, 1), &GLIDER);
        for _ in 0..4 {
            grid.step(&conway());
        }
        let expected = live_cells(&grid_with(10, 10, (2, 2), &GLIDER));
        assert_eq!(live_cells(&grid), expected);
    }

    #[test]
    fn glider_wraps_around_a_toroidal_grid() {
        // On a 6×6 torus a glider returns to its start after traveling the
        // grid diagonal: 6 cells × 4 generations per cell.
        let mut grid = grid_with(6, 6, (1, 1), &GLIDER);
        let start = live_cells(&grid);
        for _ in 0..24 {
            grid.step(&conway());
        }
        assert_eq!(live_cells(&grid), start);
    }

    #[test]
    fn dead_boundary_reports_zero_beyond_edges() {
        // A vertical blinker touching the left edge: with Dead boundary its
        // center sees exactly its two in-grid neighbors and survives, while
        // the ends die — the standard period-2 phase, no wrap contributions.
        let mut grid = grid_with(5, 5, (0, 1), &[(0, 0), (0, 1), (0, 2)]);
        grid.set_boundary(Boundary::Dead);
        grid.step(&conway());
        assert_eq!(live_cells(&grid), vec![(0, 2), (1, 2)]);
    }

    #[test]
    fn seeds_kills_every_live_cell_each_generation() {
        let seeds = LifeLike::from_rulestring("B2/S").expect("valid rulestring");
        let mut grid = grid_with(8, 8, (3, 3), &[(0, 0), (1, 0)]);
        grid.step(&seeds);
        // The original pair is gone; only newly born cells remain.
        assert_eq!(grid.get(3, 3), Some(0));
        assert_eq!(grid.get(4, 3), Some(0));
        assert!(grid.population() > 0);
    }

    #[test]
    fn generations_cells_decay_through_dying_states() {
        // A lone firing cell in Brian's Brain: nothing sustains it, so it
        // must walk 1 (firing) → 2 (dying) → 0 (dead).
        let mut grid = CellGrid::new(5, 5);
        grid.set(2, 2, 1);
        let brians_brain = Generations::new(&[2], &[], 3);

        grid.step(&brians_brain);
        assert_eq!(grid.get(2, 2), Some(2));
        grid.step(&brians_brain);
        assert_eq!(grid.get(2, 2), Some(0));
    }

    #[test]
    fn generations_counts_only_firing_neighbors_for_birth() {
        // Two firing cells give their shared neighbors a count of 2 (birth
        // in Brian's Brain); dying cells must not count.
        let mut grid = CellGrid::new(5, 5);
        grid.set(1, 2, 1);
        grid.set(3, 2, 1);
        let brians_brain = Generations::new(&[2], &[], 3);
        grid.step(&brians_brain);
        assert_eq!(grid.get(2, 2), Some(1)); // born between two firing cells
        assert_eq!(grid.get(1, 2), Some(2)); // originals now dying

        // The dying cells flank (2, 2) with count 0 — no rebirth from them.
        grid.step(&brians_brain);
        assert_eq!(grid.get(1, 2), Some(0));
    }

    #[test]
    fn wireworld_electron_travels_along_a_wire() {
        // A straight conductor with a rightward electron at the left end:
        // tail at x=0, head at x=1 (the tail sits behind the travel
        // direction, blocking backward propagation).
        let mut grid = CellGrid::new(7, 3);
        grid.set_boundary(Boundary::Dead);
        for x in 0..7 {
            grid.set(x, 1, Wireworld::CONDUCTOR);
        }
        grid.set(0, 1, Wireworld::TAIL);
        grid.set(1, 1, Wireworld::HEAD);

        grid.step(&Wireworld);
        assert_eq!(grid.get(2, 1), Some(Wireworld::HEAD));
        assert_eq!(grid.get(1, 1), Some(Wireworld::TAIL));
        assert_eq!(grid.get(0, 1), Some(Wireworld::CONDUCTOR));

        grid.step(&Wireworld);
        assert_eq!(grid.get(3, 1), Some(Wireworld::HEAD));
        assert_eq!(grid.get(2, 1), Some(Wireworld::TAIL));
    }

    #[test]
    fn wireworld_conductor_ignores_three_head_neighbors() {
        // Three heads around a conductor: count 3 does not fire (this is
        // what makes Wireworld diodes work).
        let mut grid = CellGrid::new(5, 5);
        grid.set_boundary(Boundary::Dead);
        grid.set(2, 2, Wireworld::CONDUCTOR);
        grid.set(1, 1, Wireworld::HEAD);
        grid.set(2, 1, Wireworld::HEAD);
        grid.set(3, 1, Wireworld::HEAD);
        grid.step(&Wireworld);
        assert_eq!(grid.get(2, 2), Some(Wireworld::CONDUCTOR));
    }

    #[test]
    fn rulestring_parses_known_rules() {
        assert_eq!(
            LifeLike::from_rulestring("B3/S23"),
            Ok(LifeLike::new(&[3], &[2, 3]))
        );
        assert_eq!(
            LifeLike::from_rulestring("b3/s23"),
            Ok(LifeLike::new(&[3], &[2, 3]))
        );
        assert_eq!(
            LifeLike::from_rulestring("B2/S"),
            Ok(LifeLike::new(&[2], &[]))
        );
    }

    #[test]
    fn rulestring_rejects_malformed_input() {
        assert_eq!(
            LifeLike::from_rulestring("3/23"),
            Err(ParseRuleError::MalformedRulestring)
        );
        assert_eq!(
            LifeLike::from_rulestring("B3S23"),
            Err(ParseRuleError::MalformedRulestring)
        );
        assert_eq!(
            LifeLike::from_rulestring("B9/S23"),
            Err(ParseRuleError::CountOutOfRange('9'))
        );
        assert_eq!(
            LifeLike::from_rulestring("B3/S2x"),
            Err(ParseRuleError::CountOutOfRange('x'))
        );
    }

    #[test]
    fn population_counts_all_nonzero_states() {
        let mut grid = CellGrid::new(3, 3);
        grid.set(0, 0, 1);
        grid.set(1, 1, 2);
        grid.set(2, 2, 3);
        assert_eq!(grid.population(), 3);
        grid.clear();
        assert_eq!(grid.population(), 0);
    }

    #[test]
    fn out_of_bounds_access_is_rejected_not_panicking() {
        let mut grid = CellGrid::new(4, 4);
        assert_eq!(grid.get(4, 0), None);
        assert_eq!(grid.get(0, 4), None);
        assert!(!grid.set(4, 4, 1));
        assert_eq!(grid.population(), 0);
    }

    #[test]
    fn zero_sized_grid_is_inert() {
        let mut grid = CellGrid::new(0, 0);
        grid.step(&conway());
        assert_eq!(grid.population(), 0);
        assert_eq!(grid.get(0, 0), None);
    }

    #[test]
    fn fill_with_seeds_from_coordinates() {
        let mut grid = CellGrid::new(4, 4);
        grid.fill_with(|x, y| u8::from((x + y) % 2 == 0));
        assert_eq!(grid.population(), 8);
        assert_eq!(grid.get(0, 0), Some(1));
        assert_eq!(grid.get(1, 0), Some(0));
    }

    #[test]
    fn step_works_through_a_trait_object() {
        // The app stores rules as Box<dyn Rule>; keep that path proven.
        let rules: Vec<Box<dyn Rule>> = vec![
            Box::new(conway()),
            Box::new(Generations::new(&[2], &[], 3)),
            Box::new(Wireworld),
        ];
        let mut grid = grid_with(6, 6, (1, 2), &[(0, 0), (1, 0), (2, 0)]);
        grid.step(rules[0].as_ref());
        assert_eq!(live_cells(&grid), vec![(2, 1), (2, 2), (2, 3)]);
    }
}
