//! Example of using Lumina as a game overlay.
//!
//! This demonstrates how Lumina can be integrated into an existing
//! game loop (e.g., Bevy, Godot, custom engine).

use lumina::engine::Engine;

fn main() {
    tracing_subscriber::fmt::init();

    println!("Lumina Game Overlay Example");
    println!("============================");
    println!();

    // Create engine with 240Hz simulation tick
    let mut engine = Engine::new(240);

    // Simulate a few frames
    println!("Simulating game loop frames:");
    for frame in 0..5 {
        // In a real game, this would be called each frame
        let (ticks, alpha) = engine.update();

        println!(
            "  Frame {}: {} simulation ticks, interpolation alpha = {:.3}",
            frame, ticks, alpha
        );

        // Simulate frame time (~16.6ms for 60fps)
        std::thread::sleep(std::time::Duration::from_millis(16));
    }

    println!();
    println!("Integration with existing game engines coming in future phases");
}
