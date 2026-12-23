use serde::{Deserialize, Serialize};

/// One thing a backend may or may not be able to do.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    /// Performs every [`jacana_protocol::UiAction`] but `pinch`. Includes [`Self::Pointer`],
    /// [`Self::Widgets`], [`Self::Hover`] and [`Self::Keyboard`].
    Actions,
    /// Performs the actions that only need screen coordinates: `click-at`, `drag`, `swipe` and
    /// `scroll` without a target.
    Pointer,
    /// Clicks, double-clicks and right-clicks a widget by name.
    Widgets,
    /// Hovers over a widget by name.
    Hover,
    /// Sends keys to whatever has the focus: `press-key`, and `type-text` with an empty
    /// `target_id`.
    Keyboard,
    /// Performs gestures of more than one finger: `pinch`.
    Touch,
    /// Waits until a named widget or a text shows, not just for a fixed time.
    Waits,
    /// Reports a UI tree with each screenshot.
    UiTree,
    /// Knows where on the screenshot the widgets of the tree are, so it can number them there
    /// (`som`).
    Marks,
    /// Records walkthrough clips.
    Video,
    /// Honours the environment's color scheme.
    ColorScheme,
    /// Honours the environment's scale.
    Scale,
    /// Takes checkpoints of a whole scrollable page, not just what the viewport shows.
    FullPage,
}

impl Capability {
    const fn bit(self) -> u16 {
        1 << self as u8
    }

    /// Name used in messages.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Actions => "actions",
            Self::Pointer => "pointer",
            Self::Widgets => "widgets",
            Self::Hover => "hover",
            Self::Keyboard => "keyboard",
            Self::Touch => "touch",
            Self::Waits => "waits",
            Self::UiTree => "ui-tree",
            Self::Marks => "marks",
            Self::Video => "video",
            Self::ColorScheme => "color-scheme",
            Self::Scale => "scale",
            Self::FullPage => "full-page",
        }
    }

    pub(crate) const ALL: [Self; 13] = [
        Self::Actions,
        Self::Pointer,
        Self::Widgets,
        Self::Hover,
        Self::Keyboard,
        Self::Touch,
        Self::Waits,
        Self::UiTree,
        Self::Marks,
        Self::Video,
        Self::ColorScheme,
        Self::Scale,
        Self::FullPage,
    ];
}

/// What a backend can do, or what a plan needs; checked before anything starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities(u16);

impl Capabilities {
    pub(super) const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// A set holding exactly `items`.
    #[must_use]
    pub const fn of(items: &[Capability]) -> Self {
        let mut bits = 0;
        let mut index = 0;
        while index < items.len() {
            bits |= items[index].bit();
            index += 1;
        }
        Self(bits)
    }

    #[must_use]
    pub const fn contains(self, item: Capability) -> bool {
        self.0 & item.bit() != 0
    }

    /// `self` with `item` added.
    #[must_use]
    pub const fn with(self, item: Capability) -> Self {
        Self(self.0 | item.bit())
    }

    /// `self` with [`Capability::Video`] when there is an `ffmpeg` to encode clips.
    #[must_use]
    pub(crate) fn with_clips(self) -> Self {
        if crate::ffmpeg::check().is_ok() {
            self.with(Capability::Video)
        } else {
            self
        }
    }

    /// The capabilities in `needed` that `self` lacks.
    #[must_use]
    pub fn missing(self, needed: Self) -> Vec<Capability> {
        let has = |item: Capability| {
            self.contains(item)
                || (self.contains(Capability::Actions)
                    && matches!(
                        item,
                        Capability::Pointer
                            | Capability::Widgets
                            | Capability::Hover
                            | Capability::Keyboard
                    ))
        };
        Capability::ALL
            .into_iter()
            .filter(|item| needed.contains(*item) && !has(*item))
            .collect()
    }
}

impl Serialize for Capabilities {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(
            Capability::ALL
                .into_iter()
                .filter(|item| self.contains(*item)),
        )
    }
}

impl<'de> Deserialize<'de> for Capabilities {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<Capability>::deserialize(deserializer)?;
        Ok(Self::of(&items))
    }
}
