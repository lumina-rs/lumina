# LuminaML Examples for Agent Training

This document contains complete, working LuminaML examples suitable for inclusion in agent system prompts or fine-tuning datasets.
These examples adhere to the v1.0 schema defined in `HANDOVER_AGENT_UI_FOUNDATION.md`.

---

## Simple Components

### Button Variants (Composited)

*Note: Native buttons are built from containers with interactive styles.*

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": { "flexDirection": "row", "gap": 12.0, "padding": [24, 24, 24, 24] },
    "children": [
      {
        "type": "container",
        "style": { 
          "padding": [8, 16, 8, 16], 
          "background": "#3B82F6", 
          "cornerRadii": [6, 6, 6, 6] 
        },
        "interactive": {
          "hover": { "background": "#2563EB" },
          "pressed": { "background": "#1D4ED8" }
        },
        "text": { "content": "Primary", "color": "#FFFFFF", "fontSize": 14.0 },
        "on": { "click": { "action": "click", "data": { "btn": "primary" } } }
      },
      {
        "type": "container",
        "style": { 
          "padding": [8, 16, 8, 16], 
          "background": "#E5E7EB", 
          "cornerRadii": [6, 6, 6, 6] 
        },
        "interactive": {
          "hover": { "background": "#D1D5DB" },
          "pressed": { "background": "#9CA3AF" }
        },
        "text": { "content": "Secondary", "color": "#1F2937", "fontSize": 14.0 },
        "on": { "click": { "action": "click", "data": { "btn": "secondary" } } }
      }
    ]
  }
}
```

### Text Styles

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": { "flexDirection": "column", "gap": 8.0, "padding": [24, 24, 24, 24] },
    "children": [
      {
        "type": "text",
        "text": { "content": "Heading 1", "fontSize": 32.0, "color": "#000000" }
      },
      {
        "type": "text",
        "text": { "content": "Heading 2", "fontSize": 24.0, "color": "#333333" }
      },
      {
        "type": "text",
        "text": { 
            "content": "Body text with shadow", 
            "fontSize": 16.0, 
            "shadow": { "color": "rgba(0,0,0,0.3)", "offset": [2, 2], "blur": 4.0 }
        }
      },
      {
        "type": "text",
        "text": { "content": "Small caption text", "fontSize": 12.0, "color": "#666666" }
      }
    ]
  }
}
```

### Inputs (High-Level Component)

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": { "flexDirection": "column", "gap": 16.0, "padding": [24, 24, 24, 24], "width": 300.0 },
    "children": [
      {
        "type": "input",
        "props": { "placeholder": "Text input", "inputType": "text" },
        "style": { "height": 40.0, "border": { "width": 1.0, "color": "#CCCCCC" }, "cornerRadii": [4, 4, 4, 4] },
        "on": { "change": { "action": "fieldChange", "data": { "field": "text" } } }
      },
      {
        "type": "input",
        "props": { "placeholder": "Email address", "inputType": "email" },
        "style": { "height": 40.0, "border": { "width": 1.0, "color": "#CCCCCC" }, "cornerRadii": [4, 4, 4, 4] },
        "on": { "change": { "action": "fieldChange", "data": { "field": "email" } } }
      }
    ]
  }
}
```

---

## Layout Patterns

### Card

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": {
      "flexDirection": "column",
      "width": 320.0,
      "background": "#ffffff",
      "cornerRadii": [12, 12, 12, 12],
      "shadow": { "offset": [0, 4], "softness": 12.0, "color": "rgba(0,0,0,0.1)" },
      "padding": [0, 0, 0, 0]
    },
    "children": [
      {
        "type": "image",
        "props": { "src": "https://example.com/image.jpg", "alt": "Card image", "fit": "cover" },
        "style": { "widthFraction": 1.0, "height": 180.0 }
      },
      {
        "type": "container",
        "style": { "flexDirection": "column", "gap": 8.0, "padding": [16, 16, 16, 16] },
        "children": [
          {
            "type": "text",
            "text": { "content": "Card Title", "fontSize": 18.0 }
          },
          {
            "type": "text",
            "text": {
              "content": "This is a description of the card content that provides more detail.",
              "fontSize": 14.0,
              "color": "#666666",
              "overflow": "ellipsis",
              "maxLines": 3
            }
          },
          {
            "type": "container",
            "style": { 
                "margin": [12, 0, 0, 0],
                "padding": [8, 16, 8, 16],
                "background": "#3B82F6",
                "cornerRadii": [6, 6, 6, 6]
            },
            "text": { "content": "Learn More", "color": "#FFFFFF" },
            "on": { "click": { "action": "cardAction", "data": { "card": "example" } } }
          }
        ]
      }
    ]
  }
}
```

### Two-Column Layout

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": { "flexDirection": "row", "gap": 24.0, "padding": [24, 24, 24, 24] },
    "children": [
      {
        "type": "container",
        "style": {
          "flexDirection": "column",
          "width": 250.0,
          "gap": 16.0,
          "padding": [16, 16, 16, 16],
          "background": "#f5f5f5",
          "cornerRadii": [8, 8, 8, 8]
        },
        "children": [
          { "type": "text", "text": { "content": "Sidebar", "fontSize": 18.0 } },
          { "type": "text", "text": { "content": "Navigation or filters go here", "fontSize": 14.0 } }
        ]
      },
      {
        "type": "container",
        "style": { "flexDirection": "column", "flexGrow": 1.0, "gap": 16.0 },
        "children": [
          { "type": "text", "text": { "content": "Main Content", "fontSize": 24.0 } },
          { "type": "text", "text": { "content": "The primary content area expands to fill available space.", "fontSize": 16.0 } }
        ]
      }
    ]
  }
}
```

### Centered Modal

```json
{
  "version": "1.0",
  "root": {
    "type": "container",
    "style": {
      "widthFraction": 1.0,
      "heightFraction": 1.0,
      "justifyContent": "center",
      "alignItems": "center",
      "background": "rgba(0,0,0,0.5)",
      "backdropBlur": 5.0
    },
    "children": [
      {
        "type": "container",
        "style": {
          "flexDirection": "column",
          "width": 400.0,
          "background": "#ffffff",
          "cornerRadii": [12, 12, 12, 12],
          "shadow": { "offset": [0, 8], "softness": 24.0, "color": "rgba(0,0,0,0.2)" },
          "padding": [24, 24, 24, 24],
          "gap": 16.0
        },
        "children": [
          {
            "type": "text",
            "text": { "content": "Confirm Action", "fontSize": 20.0 }
          },
          {
            "type": "text",
            "text": {
              "content": "Are you sure you want to proceed? This action cannot be undone.",
              "fontSize": 14.0,
              "color": "#666666"
            }
          },
          {
            "type": "container",
            "style": { "flexDirection": "row", "gap": 12.0, "justifyContent": "end", "margin": [8, 0, 0, 0] },
            "children": [
              {
                "type": "container",
                "style": { "padding": [8, 16, 8, 16] },
                "text": { "content": "Cancel", "color": "#666666" },
                "on": { "click": { "action": "dismiss" } }
              },
              {
                "type": "container",
                "style": { "padding": [8, 16, 8, 16], "background": "#DC2626", "cornerRadii": [6, 6, 6, 6] },
                "text": { "content": "Confirm", "color": "#FFFFFF" },
                "on": { "click": { "action": "confirm" } }
              }
            ]
          }
        ]
      }
    ]
  }
}
```

---

## Agent Prompt Template

When prompting an agent to generate LuminaML, include this context:

```
You can generate native UI using LuminaML, a JSON schema that renders directly to GPU.

Nodes:
- container: Layout wrapper (children, style)
- text: Text display (text: { content, fontSize, color... })
- image: Image (props: { src, alt, fit })
- input: Text input (props: { placeholder })

Style properties (camelCase):
- Layout: width/height (px), widthFraction (0-1), flexDirection (row/column), justifyContent, alignItems, gap, padding ([t,r,b,l]), margin
- Visual: background (color), cornerRadii ([tl,tr,br,bl]), border ({width, color}), shadow ({softness, color, offset}), opacity
- Effects: backdropBlur, distortion
- Transform: rotation (rad), skewX, scale3d

Events use semantic actions:
- on.click: { "action": "name", "data": { ... } }

Generate complete, valid JSON. All numeric values are in pixels or 0.0-1.0 fractions.
```