Prompt: Hidden Invariant Code Smell Discovery                                                                                                                                    
                                                                                                                                                                                   
  Goal: Identify implicit invariants in the codebase that could cause confusion, bugs, or duplicated logic. These are places where the code works but relies on undocumented       
  assumptions that new developers must rediscover.                                                                                                                                 
                                                                                                                                                                                   
  What to Look For                                                                                                                                                                 
                                                                                                                                                                                   
  1. Duplicated "Magic" Logic                                                                                                                                                      
  Search for similar code blocks appearing in multiple places:                                                                                                                     
  # Find functions with similar names that might have duplicated logic                                                                                                             
  rg "fn (render|process|handle|compute|calculate)" --type rust -l                                                                                                                 
  Red flags:                                                                                                                                                                       
  - Same calculation appearing in 2+ locations                                                                                                                                     
  - Comments like "must match the logic in X" or "keep in sync with Y"                                                                                                             
  - Variables named *_offset, *_adjustment, *_threshold computed identically in multiple places                                                                                    
                                                                                                                                                                                   
  2. Implicit Ordering Dependencies                                                                                                                                                
  Look for code that assumes ordering without enforcing it:                                                                                                                        
  - Slices passed as "background" vs "foreground" that rely on z-value relationships                                                                                               
  - Function call order that matters but isn't documented                                                                                                                          
  - Init functions that must be called before others                                                                                                                               
                                                                                                                                                                                   
  Search patterns:                                                                                                                                                                 
  rg "// must be called (before|after|first)" --type rust                                                                                                                          
  rg "assumes.*sorted|expects.*order" --type rust                                                                                                                                  
                                                                                                                                                                                   
  3. Silent Fallbacks/Auto-Corrections                                                                                                                                             
  Find places where the system "fixes" bad input silently:                                                                                                                         
  rg "if.*<=.*\{.*=.*\+|offset|adjust" --type rust                                                                                                                                 
  rg "clamp|min\(|max\(.*//.*fallback" --type rust                                                                                                                                 
  Red flags:                                                                                                                                                                       
  - Adjusting values when they overlap                                                                                                                                             
  - Clamping without logging/warning in debug builds                                                                                                                               
  - Default values that hide configuration errors                                                                                                                                  
                                                                                                                                                                                   
  4. Semantic vs Implementation Mismatch                                                                                                                                           
  Look for APIs where the parameter names suggest one thing but implementation does another:                                                                                       
  - Parameters named background/foreground but filtered by z-value internally                                                                                                      
  - Booleans named is_* that trigger complex conditional logic                                                                                                                     
  - Enums with variants that don't match their actual behavior                                                                                                                     
                                                                                                                                                                                   
  5. Missing Type Safety                                                                                                                                                           
  Identify primitive types that should be domain types:                                                                                                                            
  rg "f32\].*//.*index|layer|id|type" --type rust                                                                                                                                  
  rg "u32.*flags|bits" --type rust                                                                                                                                                 
  Red flags:                                                                                                                                                                       
  - Comments explaining what a number means (should be an enum)                                                                                                                    
  - Bit manipulation without named constants                                                                                                                                       
  - Index parameters that could point to wrong arrays                                                                                                                              
                                                                                                                                                                                   
  Output Format                                                                                                                                                                    
                                                                                                                                                                                   
  For each code smell found, document:                                                                                                                                             
                                                                                                                                                                                   
  1. Location: File path and line numbers                                                                                                                                          
  2. Symptom: What tipped you off (duplication, magic numbers, etc.)                                                                                                               
  3. Implicit Invariant: What assumption must hold for this code to work                                                                                                           
  4. Risk: What breaks if a new developer violates the invariant                                                                                                                   
  5. Suggested Fix: Type-safe alternative (enum, newtype, validation, etc.)                                                                                                        
                                                                                                                                                                                   
  Example Finding                                                                                                                                                                  
                                                                                                                                                                                   
  Location: src/compositor/render/mod.rs:973-1012, 1262-1300                                                                                                                       
                                                                                                                                                                                   
  Symptom: ~35 lines of identical z-offset calculation in two render paths                                                                                                         
                                                                                                                                                                                   
  Implicit Invariant: Foreground quads must have z > background quads for                                                                                                          
  ContentSelector filtering to work correctly                                                                                                                                      
                                                                                                                                                                                   
  Risk: If z-indices overlap, backdrop blur renders incorrectly with no error                                                                                                      
                                                                                                                                                                                   
  Suggested Fix: RenderLayer enum that explicitly marks quads as Background/                                                                                                       
  Foreground/Overlay, with automatic z-adjustment during sorting                                                                                                                   
                                                                                                                                                                                   
  Starting Points                                                                                                                                                                  
                                                                                                                                                                                   
  Check these areas known to have complex invariants:                                                                                                                              
  - src/compositor/ - multi-pass rendering, buffer management                                                                                                                      
  - src/backend/ - GPU buffer layouts, shader uniforms (WGSL alignment!)                                                                                                           
  - src/layout/ - tree traversal, coordinate transforms                                                                                                                            
  - src/text/ - glyph caching, atlas management                                                                                                                                    
                                                                