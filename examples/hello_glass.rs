//! Basic example demonstrating the glass effect.

use lumina::{api::Color, api::Style, api::View};

fn main() {
    env_logger::init();

    // Build a simple UI with glass effects
    let _ui = View::new()
        .style(
            Style::new()
                .background(Color::from_hex(0x1a1a2e).with_alpha(0.8))
                .corner_radius(16.0)
                .glass(20.0)
                .padding(24.0)
                .shadow(20.0, Color::BLACK.with_alpha(0.3), [0.0, 8.0]),
        )
        .child(
            View::new().style(
                Style::new()
                    .background(Color::WHITE.with_alpha(0.1))
                    .corner_radius(8.0)
                    .border(1.0, Color::WHITE.with_alpha(0.2))
                    .padding(16.0),
            ),
        );

    println!("Lumina v{}", lumina::VERSION);
    println!("Hello Glass example - UI structure created");
    println!("Full rendering integration coming in Phase 1");
}
