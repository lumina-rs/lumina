//! Hidden DOM text controls (`<input>` and `<textarea>`) backing [`WebIme`].
//!
//! Single-line and password fields use `<input>` so passwords get
//! `type="password"` isolation; multiline fields use `<textarea>` so line
//! breaks survive in the surrounding-text mirror and selection.

use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType};

use super::{WebImeError, WebImeResult, WebInputMode};

/// Which hidden DOM control is currently active for text input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ControlKind {
    /// `<input>` for single-line fields and passwords.
    Input,
    /// `<textarea>` for multiline fields so line breaks survive mirroring.
    TextArea,
}

pub(super) fn control_kind_for(content: ImeContentType) -> ControlKind {
    if content.multiline && content.kind != ImeContentKind::Password {
        ControlKind::TextArea
    } else {
        ControlKind::Input
    }
}

/// Handle to either the hidden `<input>` or `<textarea>` backing `WebIme`.
#[derive(Clone)]
pub(super) enum TextControl {
    Input(web_sys::HtmlInputElement),
    TextArea(web_sys::HtmlTextAreaElement),
}

impl TextControl {
    pub(super) fn kind(&self) -> ControlKind {
        match self {
            Self::Input(_) => ControlKind::Input,
            Self::TextArea(_) => ControlKind::TextArea,
        }
    }

    pub(super) fn element(&self) -> &web_sys::HtmlElement {
        match self {
            Self::Input(el) => el.as_ref(),
            Self::TextArea(el) => el.as_ref(),
        }
    }

    pub(super) fn value(&self) -> String {
        match self {
            Self::Input(el) => el.value(),
            Self::TextArea(el) => el.value(),
        }
    }

    pub(super) fn set_value(&self, value: &str) {
        match self {
            Self::Input(el) => el.set_value(value),
            Self::TextArea(el) => el.set_value(value),
        }
    }

    pub(super) fn set_selection_range(&self, start: u32, end: u32) {
        match self {
            Self::Input(el) => {
                let _ = el.set_selection_range(start, end);
            }
            Self::TextArea(el) => {
                let _ = el.set_selection_range(start, end);
            }
        }
    }

    fn set_input_type(&self, input_type: &str) {
        if let Self::Input(el) = self {
            el.set_type(input_type);
        }
    }

    pub(super) fn set_inactive(&self, inactive: bool) {
        let el = self.element();
        if inactive {
            let _ = el.set_attribute("aria-hidden", "true");
            let _ = el.set_attribute("tabindex", "-1");
        } else {
            let _ = el.remove_attribute("aria-hidden");
            let _ = el.remove_attribute("tabindex");
        }
    }
}

/// Styles a hidden control to be invisible but focusable, with a real layout box.
pub(super) fn style_control(control: &TextControl) -> WebImeResult<()> {
    let style = control.element().style();
    for (prop, value) in [
        // Fixed positioning: the caret rect resolves against the canvas
        // bounding rect into viewport coordinates.
        ("position", "fixed"),
        ("left", "0px"),
        ("top", "0px"),
        ("width", "1px"),
        ("height", "1px"),
        ("opacity", "0"),
        ("pointer-events", "none"),
        ("border", "none"),
        ("outline", "none"),
        ("padding", "0"),
        ("margin", "0"),
        ("resize", "none"),
        ("overflow", "hidden"),
        ("background", "transparent"),
        ("color", "transparent"),
        // iOS Safari zooms the page toward inputs with font-size < 16px.
        ("font-size", "16px"),
    ] {
        style.set_property(prop, value).map_err(WebImeError::from)?;
    }
    Ok(())
}

/// Applies the attribute set for the driver's mode.
///
/// Desktop bridges hardware-keyboard IME composition only, so assistive
/// features must not rewrite what the user types. Mobile relies on them;
/// content-type-specific attributes are applied per focused field.
pub(super) fn apply_mode_attributes(control: &TextControl, mode: WebInputMode) -> WebImeResult<()> {
    let attrs: &[(&str, &str)] = match mode {
        WebInputMode::Desktop => &[
            ("autocomplete", "off"),
            ("autocorrect", "off"),
            ("autocapitalize", "off"),
            ("spellcheck", "false"),
        ],
        WebInputMode::Mobile => &[
            ("autocomplete", "off"),
            ("autocorrect", "on"),
            ("autocapitalize", "sentences"),
            ("spellcheck", "true"),
        ],
    };
    let el = control.element();
    for (name, value) in attrs {
        el.set_attribute(name, value).map_err(WebImeError::from)?;
    }
    Ok(())
}

/// Applies content-type-specific attributes to the active hidden control.
///
/// `type=` stays `"text"` for everything except passwords on `<input>` —
/// keyboard selection comes from `inputmode=`, because non-text `type`s
/// (email, number) disable the selection APIs the mirror needs. Assistive
/// typing is only ever enabled in mobile mode, and only for free-form text;
/// machine formats (email, URIs, numbers) and passwords must not be
/// "corrected".
pub(super) fn apply_content_attributes(
    control: &TextControl,
    mode: WebInputMode,
    content: ImeContentType,
) {
    let is_password = content.kind == ImeContentKind::Password;
    let (input_type, inputmode) = match content.kind {
        ImeContentKind::Text => ("text", "text"),
        ImeContentKind::Password => ("password", "text"),
        ImeContentKind::Number => ("text", "decimal"),
        ImeContentKind::Phone => ("text", "tel"),
        ImeContentKind::Email => ("text", "email"),
        ImeContentKind::Uri => ("text", "url"),
    };

    let assistive = mode == WebInputMode::Mobile && content.kind == ImeContentKind::Text;
    let (autocorrect, autocapitalize, spellcheck) = if assistive {
        ("on", "sentences", "true")
    } else {
        ("off", "off", "false")
    };

    // "new-password" suppresses password-manager autofill popups, which
    // have no sensible anchor on an invisible input.
    let autocomplete = if is_password { "new-password" } else { "off" };

    let enterkeyhint = match content.action {
        ImeAction::None => {
            if content.multiline {
                "enter"
            } else {
                ""
            }
        }
        ImeAction::Done => "done",
        ImeAction::Go => "go",
        ImeAction::Next => "next",
        ImeAction::Previous => "previous",
        ImeAction::Search => "search",
        ImeAction::Send => "send",
    };

    control.set_input_type(input_type);
    let el = control.element();
    for (name, value) in [
        ("inputmode", inputmode),
        ("autocorrect", autocorrect),
        ("autocapitalize", autocapitalize),
        ("spellcheck", spellcheck),
        ("autocomplete", autocomplete),
    ] {
        let _ = el.set_attribute(name, value);
    }
    if enterkeyhint.is_empty() {
        let _ = el.remove_attribute("enterkeyhint");
    } else {
        let _ = el.set_attribute("enterkeyhint", enterkeyhint);
    }
}
