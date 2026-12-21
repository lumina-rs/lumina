//! Hidden DOM text controls (`<input>` and `<textarea>`) backing [`WebIme`].
//!
//! Single-line and password fields use `<input>` so passwords get
//! `type="password"` isolation; multiline fields use `<textarea>` so line
//! breaks survive in the surrounding-text mirror and selection.

use crate::api::ime::{ImeAction, ImeContentKind, ImeContentType, ImeFieldIdentity};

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

/// Applies the focused field's accessibility identity and states to the active
/// hidden control, or strips them when `identity` is `None`.
///
/// Uses `aria-readonly` rather than the HTML `readonly` attribute so mobile
/// browsers do not suppress input events on widgets that manage read-only
/// semantics themselves.
pub(super) fn apply_field_identity(control: &TextControl, identity: Option<&ImeFieldIdentity>) {
    let el = control.element();
    let set_or_remove = |name: &str, value: Option<&str>| {
        if let Some(value) = value {
            let _ = el.set_attribute(name, value);
        } else {
            let _ = el.remove_attribute(name);
        }
    };

    let Some(identity) = identity else {
        for name in [
            "aria-label",
            "aria-description",
            "placeholder",
            "aria-readonly",
            "aria-required",
            "aria-disabled",
            "role",
            "aria-haspopup",
            "aria-expanded",
            "dir",
        ] {
            let _ = el.remove_attribute(name);
        }
        return;
    };

    set_or_remove("aria-label", identity.label.as_deref());
    set_or_remove("aria-description", identity.description.as_deref());
    set_or_remove("placeholder", identity.placeholder.as_deref());
    set_or_remove("aria-readonly", identity.read_only.then_some("true"));
    set_or_remove("aria-required", identity.required.then_some("true"));
    set_or_remove("aria-disabled", identity.disabled.then_some("true"));
    set_or_remove(
        "role",
        identity.role.and_then(crate::a11y::role_to_aria_string),
    );
    set_or_remove(
        "aria-haspopup",
        identity
            .has_popup
            .map(crate::a11y::has_popup_to_aria_string),
    );
    set_or_remove(
        "aria-expanded",
        identity
            .expanded
            .map(|expanded| if expanded { "true" } else { "false" }),
    );
    set_or_remove(
        "dir",
        identity
            .direction
            .map(|dir| if dir.is_rtl() { "rtl" } else { "ltr" }),
    );
}

/// Removes all field-identity ARIA attributes from `control`.
pub(super) fn clear_field_identity(control: &TextControl) {
    apply_field_identity(control, None);
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn make_input() -> TextControl {
        let document = web_sys::window().unwrap().document().unwrap();
        let el: web_sys::HtmlInputElement = document
            .create_element("input")
            .unwrap()
            .dyn_into()
            .unwrap();
        TextControl::Input(el)
    }

    fn make_textarea() -> TextControl {
        let document = web_sys::window().unwrap().document().unwrap();
        let el: web_sys::HtmlTextAreaElement = document
            .create_element("textarea")
            .unwrap()
            .dyn_into()
            .unwrap();
        TextControl::TextArea(el)
    }

    #[wasm_bindgen_test]
    fn control_kind_for_routes_multiline_text_to_textarea_and_keeps_passwords_on_input() {
        assert_eq!(
            control_kind_for(ImeContentType::new(ImeContentKind::Text)),
            ControlKind::Input
        );
        assert_eq!(
            control_kind_for(ImeContentType::new(ImeContentKind::Text).multiline()),
            ControlKind::TextArea
        );
        assert_eq!(
            control_kind_for(ImeContentType::new(ImeContentKind::Password).multiline()),
            ControlKind::Input
        );
    }

    #[wasm_bindgen_test]
    fn style_control_and_set_inactive_configure_hidden_dom_attributes() {
        let input = make_input();
        style_control(&input).unwrap();
        let style = input.element().style();
        assert_eq!(style.get_property_value("position").unwrap(), "fixed");
        assert_eq!(style.get_property_value("opacity").unwrap(), "0");
        assert_eq!(style.get_property_value("pointer-events").unwrap(), "none");
        assert_eq!(style.get_property_value("font-size").unwrap(), "16px");

        input.set_inactive(true);
        assert_eq!(
            input.element().get_attribute("aria-hidden").as_deref(),
            Some("true")
        );
        assert_eq!(
            input.element().get_attribute("tabindex").as_deref(),
            Some("-1")
        );

        input.set_inactive(false);
        assert_eq!(input.element().get_attribute("aria-hidden"), None);
        assert_eq!(input.element().get_attribute("tabindex"), None);
    }

    #[wasm_bindgen_test]
    fn apply_mode_and_content_attributes_cover_all_kinds_and_actions() {
        let input = make_input();
        let el = input.element();

        // Desktop mode keeps assistive features disabled.
        apply_mode_attributes(&input, WebInputMode::Desktop).unwrap();
        assert_eq!(el.get_attribute("autocorrect").as_deref(), Some("off"));
        assert_eq!(el.get_attribute("autocapitalize").as_deref(), Some("off"));
        assert_eq!(el.get_attribute("spellcheck").as_deref(), Some("false"));

        // Mobile mode enables assistive features for plain text.
        apply_mode_attributes(&input, WebInputMode::Mobile).unwrap();
        assert_eq!(el.get_attribute("autocorrect").as_deref(), Some("on"));
        assert_eq!(
            el.get_attribute("autocapitalize").as_deref(),
            Some("sentences")
        );
        assert_eq!(el.get_attribute("spellcheck").as_deref(), Some("true"));

        // Content kinds map to expected `type`, `inputmode`, `autocomplete`, and mobile assistive gating.
        let cases = [
            (ImeContentKind::Text, "text", "text", "off", "on"),
            (
                ImeContentKind::Password,
                "password",
                "text",
                "new-password",
                "off",
            ),
            (ImeContentKind::Number, "text", "decimal", "off", "off"),
            (ImeContentKind::Phone, "text", "tel", "off", "off"),
            (ImeContentKind::Email, "text", "email", "off", "off"),
            (ImeContentKind::Uri, "text", "url", "off", "off"),
        ];
        for (kind, expected_type, expected_mode, expected_ac, expected_autocorrect) in cases {
            apply_content_attributes(&input, WebInputMode::Mobile, ImeContentType::new(kind));
            assert_eq!(
                el.get_attribute("type").as_deref(),
                Some(expected_type),
                "kind {kind:?} type"
            );
            assert_eq!(
                el.get_attribute("inputmode").as_deref(),
                Some(expected_mode),
                "kind {kind:?} inputmode"
            );
            assert_eq!(
                el.get_attribute("autocomplete").as_deref(),
                Some(expected_ac),
                "kind {kind:?} autocomplete"
            );
            assert_eq!(
                el.get_attribute("autocorrect").as_deref(),
                Some(expected_autocorrect),
                "kind {kind:?} autocorrect"
            );
        }

        // Actions map to `enterkeyhint`, and `ImeAction::None` removes it on single-line.
        let actions = [
            (ImeAction::Done, Some("done")),
            (ImeAction::Go, Some("go")),
            (ImeAction::Next, Some("next")),
            (ImeAction::Previous, Some("previous")),
            (ImeAction::Search, Some("search")),
            (ImeAction::Send, Some("send")),
            (ImeAction::None, None),
        ];
        for (action, expected_hint) in actions {
            apply_content_attributes(
                &input,
                WebInputMode::Desktop,
                ImeContentType::new(ImeContentKind::Text).with_action(action),
            );
            assert_eq!(
                el.get_attribute("enterkeyhint").as_deref(),
                expected_hint,
                "action {action:?}"
            );
        }

        // Multiline with `ImeAction::None` uses `enterkeyhint="enter"`.
        let textarea = make_textarea();
        apply_content_attributes(
            &textarea,
            WebInputMode::Mobile,
            ImeContentType::new(ImeContentKind::Text).multiline(),
        );
        assert_eq!(
            textarea.element().get_attribute("enterkeyhint").as_deref(),
            Some("enter")
        );
    }

    #[wasm_bindgen_test]
    fn apply_and_clear_field_identity_mirror_aria_attributes() {
        use crate::a11y::{HasPopup, Role};
        use crate::api::ResolvedDirection;

        let input = make_input();
        let el = input.element();
        let mut identity = ImeFieldIdentity::default();
        identity.label = Some("Search".to_string());
        identity.description = Some("Search docs".to_string());
        identity.placeholder = Some("Type a query".to_string());
        identity.read_only = true;
        identity.required = true;
        identity.disabled = true;
        identity.role = Some(Role::ComboBox);
        identity.has_popup = Some(HasPopup::Listbox);
        identity.expanded = Some(false);
        identity.direction = Some(ResolvedDirection::Rtl);

        apply_field_identity(&input, Some(&identity));
        assert_eq!(el.get_attribute("aria-label").as_deref(), Some("Search"));
        assert_eq!(
            el.get_attribute("aria-description").as_deref(),
            Some("Search docs")
        );
        assert_eq!(
            el.get_attribute("placeholder").as_deref(),
            Some("Type a query")
        );
        assert_eq!(el.get_attribute("aria-readonly").as_deref(), Some("true"));
        assert_eq!(el.get_attribute("aria-required").as_deref(), Some("true"));
        assert_eq!(el.get_attribute("aria-disabled").as_deref(), Some("true"));
        assert_eq!(el.get_attribute("role").as_deref(), Some("combobox"));
        assert_eq!(
            el.get_attribute("aria-haspopup").as_deref(),
            Some("listbox")
        );
        assert_eq!(el.get_attribute("aria-expanded").as_deref(), Some("false"));
        assert_eq!(el.get_attribute("dir").as_deref(), Some("rtl"));

        clear_field_identity(&input);
        for attr in [
            "aria-label",
            "aria-description",
            "placeholder",
            "aria-readonly",
            "aria-required",
            "aria-disabled",
            "role",
            "aria-haspopup",
            "aria-expanded",
            "dir",
        ] {
            assert_eq!(el.get_attribute(attr), None, "{attr} should be cleared");
        }
    }
}
