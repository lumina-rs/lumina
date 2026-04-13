//! State Management Demo
//!
//! Demonstrates Lumina's reactive state management with Signal/Effect/Computed.
//!
//! Run with: `cargo run --example state_demo`

use lumina::{Computed, Effect, Signal, effect, memo};
use std::cell::RefCell;
use std::rc::Rc;

fn main() {
    println!("=== Lumina State Management Demo ===\n");

    // ─────────────────────────────────────────────────────────────────────────
    // 1. Basic Signal Usage
    // ─────────────────────────────────────────────────────────────────────────
    println!("1. Basic Signal Usage");
    println!("─────────────────────");

    let counter = Signal::new(0);
    println!("   Initial value: {}", counter.get());

    counter.set(42);
    println!("   After set(42): {}", counter.get());

    counter.update(|v| *v += 8);
    println!("   After update +8: {}", counter.get());

    // Clones share the same underlying value
    let counter2 = counter.clone();
    counter2.set(100);
    println!(
        "   Clone modified to 100, original reads: {}",
        counter.get()
    );
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // 2. Effects - Automatic Side Effects
    // ─────────────────────────────────────────────────────────────────────────
    println!("2. Effects - Automatic Side Effects");
    println!("────────────────────────────────────");

    let temperature = Signal::new(20.0_f32);
    let log = Rc::new(RefCell::new(Vec::new()));

    // Effects run immediately and again whenever dependencies change
    let _temp_effect = Effect::new({
        let temp = temperature.clone();
        let log = log.clone();
        move || {
            let t = temp.get();
            let status = if t < 18.0 {
                "🥶 Cold"
            } else if t > 25.0 {
                "🥵 Hot"
            } else {
                "😊 Comfortable"
            };
            log.borrow_mut().push(format!("   {}°C - {}", t, status));
        }
    });

    temperature.set(15.0);
    temperature.set(30.0);
    temperature.set(22.0);

    for entry in log.borrow().iter() {
        println!("{}", entry);
    }
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // 3. Computed Values - Derived State
    // ─────────────────────────────────────────────────────────────────────────
    println!("3. Computed Values - Derived State");
    println!("───────────────────────────────────");

    let price = Signal::new(100.0_f32);
    let quantity = Signal::new(3_u32);
    let tax_rate = Signal::new(0.08_f32);

    // Computed values automatically derive from signals
    let subtotal = Computed::new({
        let p = price.clone();
        let q = quantity.clone();
        move || p.get() * q.get() as f32
    });

    let total = memo({
        let sub = subtotal.clone();
        let tax = tax_rate.clone();
        move || {
            let s = sub.get();
            s + (s * tax.get())
        }
    });

    println!("   Price: ${:.2}", price.get());
    println!("   Quantity: {}", quantity.get());
    println!("   Subtotal: ${:.2}", subtotal.get());
    println!("   Total (with tax): ${:.2}", total.get());
    println!();

    quantity.set(5);
    println!("   After changing quantity to 5:");
    println!("   Subtotal: ${:.2}", subtotal.get());
    println!("   Total: ${:.2}", total.get());
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // 4. Multiple Dependencies
    // ─────────────────────────────────────────────────────────────────────────
    println!("4. Multiple Dependencies");
    println!("────────────────────────");

    let first_name = Signal::new("John".to_string());
    let last_name = Signal::new("Doe".to_string());
    let greetings = Rc::new(RefCell::new(Vec::new()));

    let _greeting_effect = effect({
        let first = first_name.clone();
        let last = last_name.clone();
        let greetings = greetings.clone();
        move || {
            let msg = format!("   Hello, {} {}!", first.get(), last.get());
            greetings.borrow_mut().push(msg);
        }
    });

    first_name.set("Jane".to_string());
    last_name.set("Smith".to_string());

    for greeting in greetings.borrow().iter() {
        println!("{}", greeting);
    }
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // 5. Effect Lifecycle
    // ─────────────────────────────────────────────────────────────────────────
    println!("5. Effect Lifecycle");
    println!("───────────────────");

    let value = Signal::new(0);
    let runs = Rc::new(RefCell::new(0));

    {
        let _scoped_effect = Effect::new({
            let v = value.clone();
            let runs = runs.clone();
            move || {
                let _ = v.get();
                *runs.borrow_mut() += 1;
            }
        });

        value.set(1);
        value.set(2);
        println!("   Effect ran {} times while in scope", runs.borrow());
    } // Effect dropped here

    value.set(3);
    value.set(4);
    println!(
        "   Effect still at {} runs after being dropped",
        runs.borrow()
    );
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // 6. Untracked Access
    // ─────────────────────────────────────────────────────────────────────────
    println!("6. Untracked Access");
    println!("───────────────────");

    let tracked = Signal::new(0);
    let untracked_signal = Signal::new(0);
    let effect_runs = Rc::new(RefCell::new(0));

    let _mixed_effect = Effect::new({
        let t = tracked.clone();
        let u = untracked_signal.clone();
        let runs = effect_runs.clone();
        move || {
            let _ = t.get(); // This creates a dependency
            let _ = u.get_untracked(); // This does NOT create a dependency
            *runs.borrow_mut() += 1;
        }
    });

    tracked.set(1);
    println!(
        "   After modifying tracked signal: {} runs",
        effect_runs.borrow()
    );

    untracked_signal.set(1);
    untracked_signal.set(2);
    println!(
        "   After modifying untracked signal: {} runs (unchanged)",
        effect_runs.borrow()
    );
    println!();

    // ─────────────────────────────────────────────────────────────────────────
    // Summary
    // ─────────────────────────────────────────────────────────────────────────
    println!("=== Summary ===");
    println!("• Signal<T>: Reactive values that notify observers on change");
    println!("• Effect: Side effects that re-run when dependencies change");
    println!("• Computed<T>: Derived values that compute from other signals");
    println!("• get_untracked(): Read without creating a dependency");
    println!("• Effects stop when dropped - RAII-based cleanup");
}
