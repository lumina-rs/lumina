#![cfg(feature = "text-sdf")]

use lumina::text::TextRenderer;

#[test]
fn debug_font_selection() {
    let mut renderer = TextRenderer::new();
    
    // Create a simple buffer
    let buffer = renderer.create_buffer("A", 48.0, 58.0);
    
    // Get font system to inspect
    let fs = renderer.font_system();
    
    // Iterate through layout to find the font used
    for run in buffer.layout_runs() {
        for glyph in run.glyphs.iter() {
            // Access via physical_glyph
            let physical = glyph.physical((0., 0.), 1.0);
            let font_id = physical.cache_key.font_id;
            println!("Selected font_id for 'A': {:?}", font_id);
            
            if let Some(face) = fs.db().face(font_id) {
                println!("Font families: {:?}", face.families);
                println!("Font post_script_name: {:?}", face.post_script_name);
                println!("Font source: {:?}", face.source);
            }
            return; // Found it
        }
    }
    println!("No glyph found!");
}
