//! Settings window: the key, the languages and words to expect, the
//! microphone, and how dictation behaves.
//!
//! Laid out the way a Mac app's settings are: a toolbar of tabs along the top,
//! and under each a few rounded groups, the name of a setting on the left and
//! its control on the right, with a line of explanation under the group rather
//! than wedged between the controls.
//!
//! The key lives in `~/Library/Application Support/voi/config.env` and the rest
//! in `settings.json` beside it — never in the bundle. That is what makes the
//! app handable to someone else: they get the same binary and type their own
//! key on first run, rather than inheriting yours or needing a rebuild.
//!
//! Everything here is saved to disk and read back when the window opens. A
//! control that only changes the running session is a bug, not a feature.
//! Launch at login is the one setting kept by macOS rather than by us — see
//! [`crate::mac::login`] — and it is read back from macOS the same way.
//!
//! There is no Save button. A window of preferences with a button that has to
//! be pressed afterwards is a window that lies to you: it shows the setting you
//! chose while running on the one you had. Instead the panel is read a couple of
//! times a second while it is open, and written whenever what it says differs
//! from what is on disk — see [`Settings::autosave`]. The one exception is the
//! API key, which is left alone while the cursor is still in it, because half a
//! key saved is a key that does not work.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{msg_send, sel, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSBox, NSBoxType, NSButton, NSButtonType, NSCellImagePosition, NSColor,
    NSControlSize, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSFontWeightSemibold, NSImage,
    NSLineBreakMode, NSPasteboard, NSPasteboardTypeString, NSPopUpButton, NSScrollView, NSSecureTextField, NSSlider, NSSwitch,
    NSTabViewController, NSTabViewControllerTabStyle, NSTabViewItem, NSTextAlignment,
    NSTextField, NSTextView, NSTitlePosition, NSTokenField, NSView, NSViewController, NSWindow,
    NSWindowOrderingMode, NSWindowStyleMask, NSWindowToolbarStyle,
};
use objc2_foundation::{ns_string, MainThreadMarker, NSPoint, NSRect, NSSize, NSString};
use voi_core::prefs::{self, DictationKey, DictationMode, Prefs};

/// Every tab is the same size, so switching between them never makes the
/// window jump.
const WIDTH: f64 = 560.0;
const HEIGHT: f64 = 500.0;
/// Space between the window's edge and the groups.
const PAD: f64 = 20.0;
/// Width of a group.
const GROUP: f64 = WIDTH - 2.0 * PAD;
/// Inside a group: from its edge to a row's label, and to a row's control.
const INSET: f64 = 16.0;
const INSET_RIGHT: f64 = 14.0;
/// Height of an ordinary row.
const ROW: f64 = 44.0;
/// Width of the wide controls on the right of a row.
const FIELD: f64 = 290.0;
/// What the footer at the bottom of every tab takes.
const FOOTER: f64 = 44.0;

/// One tab's worth of view, laid out downward from the top edge.
///
/// AppKit measures from the bottom left, so `y` is the top of the next thing to
/// place and every frame is written as `y - height`.
struct Page {
    mtm: MainThreadMarker,
    view: Retained<NSView>,
    y: f64,
    /// The background of the group being filled, and where it began, until
    /// [`Page::end_group`] knows how tall it is.
    group: Option<(Retained<NSBox>, f64)>,
    rows: usize,
}

impl Page {
    fn new(mtm: MainThreadMarker) -> Self {
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, HEIGHT));
        let view: Retained<NSView> = unsafe { msg_send![NSView::alloc(mtm), initWithFrame: frame] };
        Self { mtm, view, y: HEIGHT - PAD, group: None, rows: 0 }
    }

    fn add(&self, view: &NSView) {
        self.view.addSubview(view);
    }

    /// The name of a group, above it.
    fn header(&mut self, text: &str) {
        let label = NSTextField::labelWithString(&NSString::from_str(text), self.mtm);
        label.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, unsafe { NSFontWeightSemibold })));
        label.setFrame(NSRect::new(NSPoint::new(PAD + 4.0, self.y - 17.0), NSSize::new(GROUP, 17.0)));
        self.add(&label);
        self.y -= 17.0 + 8.0;
    }

    /// Starts a rounded group. Its rows follow; [`Page::end_group`] closes it.
    fn begin_group(&mut self) {
        let background: Retained<NSBox> = unsafe {
            msg_send![NSBox::alloc(self.mtm), initWithFrame: NSRect::ZERO]
        };
        background.setBoxType(NSBoxType::Custom);
        background.setTitlePosition(NSTitlePosition::NoTitle);
        background.setCornerRadius(10.0);
        background.setBorderWidth(0.5);
        background.setBorderColor(&NSColor::separatorColor());
        background.setFillColor(&NSColor::quinarySystemFillColor());
        // Behind whatever the rows put on top of it.
        self.view.addSubview_positioned_relativeTo(&background, NSWindowOrderingMode::Below, None);
        self.group = Some((background, self.y));
        self.rows = 0;
    }

    /// A row in the open group, with `label` on the left. Returns the middle
    /// of the row, for lining the control up with the label.
    fn row(&mut self, label: &str, height: f64) -> f64 {
        if self.rows > 0 {
            // A hairline between rows, indented to where the labels start.
            let line: Retained<NSBox> = unsafe {
                msg_send![
                    NSBox::alloc(self.mtm),
                    initWithFrame: NSRect::new(
                        NSPoint::new(PAD + INSET, self.y - 0.5),
                        NSSize::new(GROUP - INSET, 1.0)
                    )
                ]
            };
            line.setBoxType(NSBoxType::Separator);
            self.add(&line);
        }
        self.rows += 1;
        let middle = self.y - height / 2.0;
        let text = NSTextField::labelWithString(&NSString::from_str(label), self.mtm);
        text.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        text.setFrame(NSRect::new(
            NSPoint::new(PAD + INSET, middle - 8.5),
            NSSize::new(GROUP - INSET - FIELD - INSET_RIGHT - 8.0, 17.0),
        ));
        self.add(&text);
        self.y -= height;
        middle
    }

    fn end_group(&mut self) {
        if let Some((background, top)) = self.group.take() {
            background.setFrame(NSRect::new(
                NSPoint::new(PAD, self.y),
                NSSize::new(GROUP, top - self.y),
            ));
        }
        self.y -= 6.0;
    }

    /// Where a control `size` big goes, right-aligned in a row whose middle is
    /// `middle`.
    fn right(size: NSSize, middle: f64) -> NSRect {
        NSRect::new(
            NSPoint::new(PAD + GROUP - INSET_RIGHT - size.width, middle - size.height / 2.0),
            size,
        )
    }

    /// A quiet line or two of explanation, under a group.
    fn hint(&mut self, text: &str) {
        let label = NSTextField::wrappingLabelWithString(&NSString::from_str(text), self.mtm);
        label.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
        label.setSelectable(false);
        let width = GROUP - 8.0;
        label.setPreferredMaxLayoutWidth(width);
        let height = label.fittingSize().height.ceil();
        label.setFrame(NSRect::new(NSPoint::new(PAD + 4.0, self.y - height), NSSize::new(width, height)));
        self.add(&label);
        self.y -= height + 18.0;
    }

    /// The bottom of every tab: what was last saved on the left, which build
    /// this is on the right.
    fn footer(&self) -> Retained<NSTextField> {
        let status = NSTextField::wrappingLabelWithString(ns_string!(""), self.mtm);
        status.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));
        status.setSelectable(false);
        status.setMaximumNumberOfLines(2);
        status.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        status.setFrame(NSRect::new(
            NSPoint::new(PAD + 4.0, 10.0),
            NSSize::new(GROUP - 190.0, FOOTER - 16.0),
        ));
        self.add(&status);

        // Where a version number belongs: quiet, in the corner, and there when
        // somebody asks "which one are you running".
        let build = NSTextField::labelWithString(&NSString::from_str(&crate::mac::version_line()), self.mtm);
        build.setFont(Some(&NSFont::systemFontOfSize(10.0)));
        build.setTextColor(Some(&NSColor::tertiaryLabelColor()));
        build.setAlignment(NSTextAlignment::Right);
        build.setFrame(NSRect::new(
            NSPoint::new(PAD + GROUP - 180.0, 10.0),
            NSSize::new(176.0, 14.0),
        ));
        self.add(&build);
        status
    }

    /// Wraps the page as a tab with a symbol from SF Symbols.
    fn into_tab(self, title: &str, symbol: &str) -> Retained<NSTabViewItem> {
        let controller = NSViewController::new(self.mtm);
        controller.setView(&self.view);
        controller.setTitle(Some(&NSString::from_str(title)));
        controller.setPreferredContentSize(NSSize::new(WIDTH, HEIGHT));
        let item = NSTabViewItem::tabViewItemWithViewController(&controller);
        item.setLabel(&NSString::from_str(title));
        item.setImage(
            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(symbol),
                Some(&NSString::from_str(title)),
            )
            .as_deref(),
        );
        item
    }
}

pub struct Settings {
    window: Retained<NSWindow>,
    _tabs: Retained<NSTabViewController>,
    key: Retained<NSSecureTextField>,
    languages: Retained<NSTokenField>,
    context: Retained<NSTextView>,
    count: Retained<NSTextField>,
    /// Dictionary ▸ Copy and Paste List.
    copy: Retained<NSButton>,
    paste: Retained<NSButton>,
    microphone: Retained<NSPopUpButton>,
    /// What each entry of `microphone` stands for: `None` is the system's
    /// default, the rest are names.
    microphones: RefCell<Vec<Option<String>>>,
    mode: Retained<NSPopUpButton>,
    hotkey: Retained<NSPopUpButton>,
    follow: Retained<NSSwitch>,
    spot: Retained<crate::mac::spotgrid::SpotGrid>,
    margin: Retained<NSSlider>,
    /// Puts the distance back to its default; only there when it is not.
    margin_reset: Retained<NSButton>,
    sounds: Retained<NSSwitch>,
    launch: Retained<NSSwitch>,
    /// Polish ▸ the switch, the OpenRouter key, the instructions and their
    /// reset.
    polish: Retained<NSSwitch>,
    polish_key: Retained<NSSecureTextField>,
    polish_prompt: Retained<NSTextView>,
    polish_reset: Retained<NSButton>,
    /// The OpenRouter key as last written, like `key_seen`.
    polish_key_seen: RefCell<Option<String>>,
    /// OpenRouter's answer about a key just saved, still to be said.
    polish_key_check: RefCell<Option<tokio::sync::oneshot::Receiver<anyhow::Result<()>>>>,
    /// What macOS last said about launching at login, so a poll that finds
    /// the switch where it was asks nothing of it.
    launch_seen: Cell<bool>,
    /// How much room each tab has left above its footer. Below zero, the
    /// last thing on it runs into the footer.
    spare: Vec<(&'static str, f64)>,
    /// The footer of each tab, all saying the same thing.
    status: Vec<Retained<NSTextField>>,
    /// What was last written, so a poll that finds nothing changed does
    /// nothing. Without it the panel would rewrite the file twice a second for
    /// as long as it is open.
    last: RefCell<Option<Prefs>>,
    /// And the key as last written, which does not live in `Prefs` — it has
    /// its own file, and is only rewritten when it actually changes.
    key_seen: RefCell<Option<String>>,
}

impl Settings {
    pub fn new(mtm: MainThreadMarker) -> Self {
        let mut status = Vec::new();
        let mut spare = Vec::new();

        // General: what the transcriber needs to know.
        let mut general = Page::new(mtm);
        general.header("Soniox");
        general.begin_group();
        let middle = general.row("API key", ROW);
        // Secure: a key on screen is a key over someone's shoulder.
        let key: Retained<NSSecureTextField> = unsafe {
            msg_send![
                NSSecureTextField::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(FIELD, 22.0), middle)
            ]
        };
        key.setPlaceholderString(Some(ns_string!("Paste your key")));
        general.add(&key);
        let middle = general.row("Languages", ROW);
        // A token field, not a plain one: it shows each language as its own
        // chip and takes a comma to end one, which is the control this is.
        let languages: Retained<NSTokenField> = unsafe {
            msg_send![
                NSTokenField::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(FIELD, 22.0), middle)
            ]
        };
        general.add(&languages);
        general.end_group();
        general.hint(
            "Get a key at console.soniox.com — it is stored on this Mac only. Languages are \
             the ones that may turn up in your audio, as names or codes: English, uk, ru.",
        );
        general.header("Startup");
        general.begin_group();
        let middle = general.row("Launch at login", ROW);
        let launch = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO);
        launch.setFrame(Page::right(launch.fittingSize(), middle));
        general.add(&launch);
        general.end_group();
        general.hint(
            "Voi starts in the menu bar when you log in, so the dictation key works from the \
             first minute. The same switch is in System Settings ▸ General ▸ Login Items.",
        );
        spare.push(("General", general.y - FOOTER));
        status.push(general.footer());

        // Audio: which microphone, and whether dictation makes a sound.
        let mut audio = Page::new(mtm);
        audio.header("Input");
        audio.begin_group();
        let middle = audio.row("Microphone", ROW);
        let microphone: Retained<NSPopUpButton> = unsafe {
            msg_send![
                NSPopUpButton::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(FIELD, 26.0), middle),
                pullsDown: false
            ]
        };
        audio.add(&microphone);
        let middle = audio.row("Start and stop sounds", ROW);
        let sounds = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO);
        sounds.setFrame(Page::right(sounds.fittingSize(), middle));
        audio.add(&sounds);
        audio.end_group();
        audio.hint(
            "Used for dictation and for your side of a call. AirPods switch from music to \
             headset mode whenever their microphone opens, which interrupts what is playing \
             and takes a second or two — choose the MacBook's microphone to keep them for \
             listening only. Dictation sounds tell you it heard the key while you look at \
             what you are typing into.",
        );
        spare.push(("Audio", audio.y - FOOTER));
        status.push(audio.footer());

        // Dictation: the key, and where the window turns up.
        let mut dictation = Page::new(mtm);
        dictation.header("Shortcut");
        dictation.begin_group();
        let middle = dictation.row("Key", ROW);
        // A list rather than the one key that suits a Mac, because the other
        // platforms have their own and this is where they will go.
        let hotkey: Retained<NSPopUpButton> = unsafe {
            msg_send![
                NSPopUpButton::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(200.0, 26.0), middle),
                pullsDown: false
            ]
        };
        for key in DictationKey::ALL {
            hotkey.addItemWithTitle(&NSString::from_str(key.label()));
        }
        dictation.add(&hotkey);
        let middle = dictation.row("Mode", ROW);
        let mode: Retained<NSPopUpButton> = unsafe {
            msg_send![
                NSPopUpButton::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(200.0, 26.0), middle),
                pullsDown: false
            ]
        };
        for title in ["Hold to talk", "Click on, click off"] {
            mode.addItemWithTitle(&NSString::from_str(title));
        }
        dictation.add(&mode);
        dictation.end_group();
        dictation.hint(
            "Speak while it listens; it is typed where the cursor is when it stops. Let go \
             with the pointer on the window to throw it away instead.",
        );

        dictation.header("Window");
        dictation.begin_group();
        let middle = dictation.row("Follow pointer", ROW);
        let follow = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO);
        follow.setFrame(Page::right(follow.fittingSize(), middle));
        dictation.add(&follow);
        // The place it appears, pointed at rather than named.
        let middle = dictation.row("Position on screen", crate::mac::spotgrid::SIZE.height + 20.0);
        let spot = crate::mac::spotgrid::SpotGrid::new(mtm, Page::right(crate::mac::spotgrid::SIZE, middle));
        dictation.add(&spot);
        let middle = dictation.row("Distance from the edge", ROW);
        let margin: Retained<NSSlider> = unsafe {
            msg_send![
                NSSlider::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(200.0, 22.0), middle)
            ]
        };
        margin.setMinValue(6.0);
        margin.setMaxValue(220.0);
        dictation.add(&margin);
        // A toggle rather than a push button so the poll can see it was
        // pressed: it reads "on", puts the default back, and turns it off.
        let margin_reset: Retained<NSButton> = unsafe {
            msg_send![
                NSButton::alloc(mtm),
                initWithFrame: NSRect::new(
                    NSPoint::new(margin.frame().origin.x - 26.0, middle - 10.0),
                    NSSize::new(20.0, 20.0)
                )
            ]
        };
        margin_reset.setButtonType(NSButtonType::PushOnPushOff);
        margin_reset.setBordered(false);
        margin_reset.setImagePosition(NSCellImagePosition::ImageOnly);
        margin_reset.setImage(
            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                ns_string!("arrow.counterclockwise"),
                Some(ns_string!("Reset")),
            )
            .as_deref(),
        );
        margin_reset.setToolTip(Some(&NSString::from_str(&format!(
            "Back to {:.0} pt",
            prefs::DEFAULT_MARGIN
        ))));
        dictation.add(&margin_reset);
        dictation.end_group();
        dictation.hint(
            "Above the pointer and to its right; left of it or under it where the screen \
             runs out. Never on it — the pointer on the window throws a dictation away.",
        );
        spare.push(("Dictation", dictation.y - FOOTER));
        status.push(dictation.footer());

        // Dictionary: the words to expect, with room to see them.
        let mut dictionary = Page::new(mtm);
        dictionary.header("Words to expect");
        dictionary.hint(
            "Names, jargon and product names that come up in your calls. Commas or new \
             lines between them. A hint, not a filter: nothing is forced to match.",
        );
        dictionary.y += 8.0;
        let box_top = dictionary.y;
        let box_bottom = FOOTER + 26.0;
        dictionary.begin_group();
        dictionary.y = box_bottom;
        dictionary.end_group();
        let inner = NSRect::new(
            NSPoint::new(PAD + 6.0, box_bottom + 6.0),
            NSSize::new(GROUP - 12.0, box_top - box_bottom - 12.0),
        );
        let scroll: Retained<NSScrollView> =
            unsafe { msg_send![NSScrollView::alloc(mtm), initWithFrame: inner] };
        scroll.setHasVerticalScroller(true);
        scroll.setDrawsBackground(false);
        let context: Retained<NSTextView> = unsafe {
            msg_send![
                NSTextView::alloc(mtm),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), inner.size)
            ]
        };
        context.setRichText(false);
        context.setAllowsUndo(true);
        context.setDrawsBackground(false);
        context.setFont(Some(&NSFont::systemFontOfSize(13.0)));
        context.setTextContainerInset(NSSize::new(4.0, 6.0));
        context.setVerticallyResizable(true);
        context.setHorizontallyResizable(false);
        context.setMinSize(NSSize::new(0.0, 0.0));
        context.setMaxSize(NSSize::new(1.0e6, 1.0e6));
        if let Some(container) = unsafe { context.textContainer() } {
            container.setWidthTracksTextView(true);
        }
        scroll.setDocumentView(Some(&context));
        dictionary.add(&scroll);
        let count = NSTextField::labelWithString(ns_string!(""), mtm);
        count.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(11.0, 0.0)));
        count.setTextColor(Some(&NSColor::secondaryLabelColor()));
        count.setAlignment(NSTextAlignment::Right);
        count.setFrame(NSRect::new(
            NSPoint::new(PAD + GROUP - 260.0, box_bottom - 20.0),
            NSSize::new(256.0, 14.0),
        ));
        dictionary.add(&count);
        // Under the box on the left, level with the count: the whole list out
        // as one line, and a list from elsewhere in. Their target is the app,
        // given in `set_target`.
        let mut left = PAD;
        let buttons = ["Copy", "Paste List"].map(|title| {
            let button = unsafe {
                NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm)
            };
            button.setControlSize(NSControlSize::Small);
            button.setFont(Some(&NSFont::systemFontOfSize(11.0)));
            button.sizeToFit();
            let size = button.frame().size;
            button.setFrame(NSRect::new(
                NSPoint::new(left, box_bottom - 13.0 - size.height / 2.0),
                size,
            ));
            left += size.width + 4.0;
            dictionary.add(&button);
            button
        });
        let [copy, paste] = buttons;
        copy.setToolTip(Some(ns_string!("Every word, one line, commas between")));
        paste.setToolTip(Some(ns_string!("Add the words on the clipboard; ones already here are skipped")));
        spare.push(("Dictionary", dictionary.y - FOOTER));
        status.push(dictionary.footer());

        // Polish: a language model tidies the dictation before it is pasted.
        let mut polish_page = Page::new(mtm);
        polish_page.header("Polish");
        polish_page.begin_group();
        let middle = polish_page.row("Polish before pasting", ROW);
        let polish = NSSwitch::initWithFrame(NSSwitch::alloc(mtm), NSRect::ZERO);
        polish.setFrame(Page::right(polish.fittingSize(), middle));
        polish_page.add(&polish);
        let middle = polish_page.row("OpenRouter key", ROW);
        let polish_key: Retained<NSSecureTextField> = unsafe {
            msg_send![
                NSSecureTextField::alloc(mtm),
                initWithFrame: Page::right(NSSize::new(FIELD, 22.0), middle)
            ]
        };
        polish_key.setPlaceholderString(Some(ns_string!("Paste your key")));
        polish_page.add(&polish_key);
        polish_page.end_group();
        polish_page.hint(
            "Takes out fillers and false starts and sets out lists, in about half a second. \
             Only providers that keep nothing; if it fails, it is pasted as heard. \
             Key at openrouter.ai/keys.",
        );
        polish_page.header("Instructions");
        let box_top = polish_page.y;
        let box_bottom = FOOTER + 26.0;
        polish_page.begin_group();
        polish_page.y = box_bottom;
        polish_page.end_group();
        let inner = NSRect::new(
            NSPoint::new(PAD + 6.0, box_bottom + 6.0),
            NSSize::new(GROUP - 12.0, box_top - box_bottom - 12.0),
        );
        let scroll: Retained<NSScrollView> =
            unsafe { msg_send![NSScrollView::alloc(mtm), initWithFrame: inner] };
        scroll.setHasVerticalScroller(true);
        scroll.setDrawsBackground(false);
        let polish_prompt: Retained<NSTextView> = unsafe {
            msg_send![
                NSTextView::alloc(mtm),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), inner.size)
            ]
        };
        polish_prompt.setRichText(false);
        polish_prompt.setAllowsUndo(true);
        polish_prompt.setDrawsBackground(false);
        polish_prompt.setFont(Some(&NSFont::systemFontOfSize(12.0)));
        polish_prompt.setTextContainerInset(NSSize::new(4.0, 6.0));
        polish_prompt.setVerticallyResizable(true);
        polish_prompt.setHorizontallyResizable(false);
        polish_prompt.setMinSize(NSSize::new(0.0, 0.0));
        polish_prompt.setMaxSize(NSSize::new(1.0e6, 1.0e6));
        // Typed quotes would turn the prompt's straight ones curly.
        polish_prompt.setAutomaticQuoteSubstitutionEnabled(false);
        polish_prompt.setAutomaticDashSubstitutionEnabled(false);
        if let Some(container) = unsafe { polish_prompt.textContainer() } {
            container.setWidthTracksTextView(true);
        }
        scroll.setDocumentView(Some(&polish_prompt));
        polish_page.add(&scroll);
        // Back to the built-in instructions; only there when they differ.
        let polish_reset = unsafe {
            NSButton::buttonWithTitle_target_action(ns_string!("Reset"), None, None, mtm)
        };
        polish_reset.setButtonType(NSButtonType::PushOnPushOff);
        polish_reset.setControlSize(NSControlSize::Small);
        polish_reset.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        polish_reset.sizeToFit();
        let size = polish_reset.frame().size;
        polish_reset.setFrame(NSRect::new(
            NSPoint::new(PAD, box_bottom - 13.0 - size.height / 2.0),
            size,
        ));
        polish_reset.setToolTip(Some(ns_string!("Back to Voi's own instructions")));
        polish_page.add(&polish_reset);
        spare.push(("Polish", polish_page.y - FOOTER));
        status.push(polish_page.footer());

        let tabs = NSTabViewController::new(mtm);
        tabs.setTabStyle(NSTabViewControllerTabStyle::Toolbar);
        tabs.addTabViewItem(&general.into_tab("General", "gearshape"));
        tabs.addTabViewItem(&audio.into_tab("Audio", "mic"));
        tabs.addTabViewItem(&dictation.into_tab("Dictation", "command"));
        tabs.addTabViewItem(&dictionary.into_tab("Dictionary", "character.book.closed"));
        tabs.addTabViewItem(&polish_page.into_tab("Polish", "wand.and.stars"));

        let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(WIDTH, HEIGHT));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                frame,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // Kept alive between openings, so the fields are reused rather than
        // rebuilt — and so what you typed is still there if you close it.
        unsafe { window.setReleasedWhenClosed(false) };
        window.setContentViewController(Some(&tabs));
        // Icons over their names, centred: the look of a Mac app's settings.
        window.setToolbarStyle(NSWindowToolbarStyle::Preference);
        window.setContentSize(NSSize::new(WIDTH, HEIGHT));
        window.center();

        Self {
            window,
            _tabs: tabs,
            key,
            languages,
            context,
            count,
            copy,
            paste,
            microphone,
            microphones: RefCell::new(Vec::new()),
            mode,
            hotkey,
            follow,
            spot,
            margin,
            margin_reset,
            sounds,
            launch,
            launch_seen: Cell::new(false),
            polish,
            polish_key,
            polish_prompt,
            polish_reset,
            polish_key_seen: RefCell::new(None),
            polish_key_check: RefCell::new(None),
            spare,
            status,
            last: RefCell::new(None),
            key_seen: RefCell::new(None),
        }
    }

    /// Room left above the footer, tab by tab — for checking a layout without
    /// putting the window on screen.
    pub fn spare(&self) -> &[(&'static str, f64)] {
        &self.spare
    }

    /// Where the dictionary's Copy and Paste List send their clicks: the app,
    /// which hands them back to [`Settings::copy_dictionary`] and
    /// [`Settings::paste_list`]. AppKit does not retain a target; the app
    /// outlives this window.
    pub fn set_target(&self, target: &AnyObject) {
        unsafe {
            self.copy.setTarget(Some(target));
            self.copy.setAction(Some(sel!(copyDictionary:)));
            self.paste.setTarget(Some(target));
            self.paste.setAction(Some(sel!(pasteDictionary:)));
        }
    }

    /// The whole dictionary on `board` as one line, commas between: what Voi
    /// Mobile takes, and what Paste List takes back. Returns how many words.
    pub fn copy_dictionary(&self, board: &NSPasteboard) -> usize {
        let terms = prefs::parse_list(&self.context.string().to_string());
        board.clearContents();
        let line = NSString::from_str(&prefs::join_list(&terms));
        if board.setString_forType(&line, unsafe { NSPasteboardTypeString }) {
            self.report(&format!("Copied {} as one line.", terms_word(terms.len())));
        } else {
            self.report("The clipboard would not take the dictionary.");
        }
        terms.len()
    }

    /// The words on `board` added to the end of the dictionary — commas,
    /// semicolons or line breaks between them — skipping any already in it,
    /// and saved at once. Returns how many were added and how many skipped.
    pub fn paste_list(&self, board: &NSPasteboard) -> (usize, usize) {
        let pasted = board
            .stringForType(unsafe { NSPasteboardTypeString })
            .map(|s| s.to_string())
            .unwrap_or_default();
        let mut terms = prefs::parse_list(&self.context.string().to_string());
        let (added, skipped) = prefs::merge_list(&mut terms, &pasted);
        if added > 0 {
            self.context.setString(&NSString::from_str(&prefs::join_list(&terms)));
            self.tidy();
            // Saved now rather than at the next poll, so this receipt is not
            // overwritten by that one — unless saving said something else.
            if let Some(said) = self.autosave() {
                if self.last.borrow().as_ref() != Some(&self.snapshot()) {
                    self.report(&said);
                    return (added, skipped);
                }
            }
        }
        self.report(&match (added, skipped) {
            (0, 0) => "No words on the clipboard.".to_string(),
            (0, _) => format!("Nothing new: {} already here.", terms_word(skipped)),
            (_, 0) => format!("Added {}.", terms_word(added)),
            _ => format!("Added {}; {} already here.", terms_word(added), skipped),
        });
        (added, skipped)
    }

    /// Show the window, filled in with whatever is stored.
    pub fn show(&self) {
        self.fill();
        self.window.makeKeyAndOrderFront(None);
        // A background app has to raise itself, or the window opens behind
        // whatever you were looking at.
        if let Some(mtm) = MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).activate();
        }
    }

    /// Each tab, drawn into `dir` as `settings-{tab}.png` without the window
    /// ever going on screen — for comparing with the Windows build.
    pub fn render_tabs(&self, dir: &std::path::Path) {
        self.fill();
        for (i, name) in ["general", "audio", "dictation", "dictionary"].iter().enumerate() {
            self._tabs.setSelectedTabViewItemIndex(i as isize);
            if crate::mac::shot::showcase() {
                // The chosen tab's highlight is the window server's to draw;
                // in a bitmap it is a blank white box over its label.
                if let Some(toolbar) = self.window.toolbar() {
                    toolbar.setSelectedItemIdentifier(None);
                }
            }
            // The whole frame — title bar, toolbar and background — not just
            // the content, which is drawn over a background it does not paint.
            if let Some(view) = self.window.contentView() {
                view.layoutSubtreeIfNeeded();
                let frame = unsafe { view.superview() }.unwrap_or(view);
                crate::mac::shot::png(&frame, &dir.join(format!("settings-{name}.png")));
            }
        }
    }

    /// Every control set from what is stored.
    fn fill(&self) {
        if let Ok(key) = voi_core::find_api_key() {
            self.key.setStringValue(&NSString::from_str(&key));
            *self.key_seen.borrow_mut() = Some(key);
        }
        if let Some(key) = voi_core::polish::find_key() {
            self.polish_key.setStringValue(&NSString::from_str(&key));
            *self.polish_key_seen.borrow_mut() = Some(key);
        }
        let saved = prefs::load();
        self.polish.setState(if saved.polish { NSControlStateValueOn } else { NSControlStateValueOff });
        self.polish_prompt
            .setString(&NSString::from_str(voi_core::polish::prompt_of(&saved)));
        self.languages
            .setStringValue(&NSString::from_str(&prefs::join_list(&saved.languages)));
        self.context
            .setString(&NSString::from_str(&prefs::join_list(&saved.terms)));
        // Start hearing about microphones coming and going, and drop whatever
        // was heard while the window was shut: the list is built fresh here.
        voi_audio::watch::inputs_changed();
        self.fill_microphones(saved.microphone.as_deref());

        self.mode.selectItemAtIndex(match saved.dictation_mode {
            DictationMode::PushToTalk => 0,
            DictationMode::Toggle => 1,
        });
        let key = DictationKey::ALL
            .iter()
            .position(|k| *k == saved.dictation_key)
            .unwrap_or(0);
        self.hotkey.selectItemAtIndex(key as isize);
        self.follow.setState(if saved.dictation_follow_pointer {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        self.spot.choose(saved.dictation_spot);
        self.margin.setDoubleValue(saved.dictation_margin);
        self.sounds.setState(if saved.sounds {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        let launch = crate::mac::login::status();
        self.launch.setState(if launch.wanted() {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
        self.launch_seen.set(launch.wanted());
        // What is on disk is now what is on screen, so the first poll after
        // opening finds nothing to do.
        *self.last.borrow_mut() = Some(saved);
        self.tidy();

        // Pressing keys for you is a permission of its own, and it is the half
        // of dictation that puts the words where they were going. Say so here
        // rather than after the first time it silently only copies.
        let path = prefs::path().map(|p| p.display().to_string()).unwrap_or_default();
        let note = if crate::mac::paste::may_press_keys() {
            path
        } else {
            "Voi needs Accessibility to type for you — System Settings ▸ Privacy & Security ▸ Accessibility. Until then dictation copies to the clipboard.".to_string()
        };
        self.report(&note);
    }

    /// The microphones as they are right now — they come and go — with the
    /// chosen one selected. One that is chosen but not connected stays in the
    /// list, so opening the window never quietly forgets it.
    fn fill_microphones(&self, chosen: Option<&str>) {
        let (names, default) = voi_audio::inputs();
        let mut choices: Vec<Option<String>> = vec![None];
        self.microphone.removeAllItems();
        let first = match &default {
            Some(name) => format!("System default ({name})"),
            None => "System default".to_string(),
        };
        self.microphone.addItemWithTitle(&NSString::from_str(&first));
        for name in &names {
            self.microphone.addItemWithTitle(&NSString::from_str(name));
            choices.push(Some(name.clone()));
        }
        if let Some(chosen) = chosen.filter(|c| !names.iter().any(|n| n == c)) {
            self.microphone
                .addItemWithTitle(&NSString::from_str(&format!("{chosen} (not connected)")));
            choices.push(Some(chosen.to_string()));
        }
        let index = choices.iter().position(|c| c.as_deref() == chosen).unwrap_or(0);
        self.microphone.selectItemAtIndex(index as isize);
        *self.microphones.borrow_mut() = choices;
    }

    /// Which microphone the list has selected; `None` is the system default.
    fn chosen_microphone(&self) -> Option<String> {
        self.microphones
            .borrow()
            .get(self.microphone.indexOfSelectedItem().max(0) as usize)
            .cloned()
            .flatten()
    }

    /// Whether the window is up. Nothing is polled while it is not.
    pub fn open(&self) -> bool {
        self.window.isVisible()
    }

    /// Small things that follow from what the controls say: the reset button
    /// is only there when there is something to reset, and the dictionary
    /// says how full it is.
    fn tidy(&self) {
        if self.margin_reset.state() == NSControlStateValueOn {
            self.margin_reset.setState(NSControlStateValueOff);
            self.margin.setDoubleValue(prefs::DEFAULT_MARGIN);
        }
        self.margin_reset
            .setHidden((self.margin.doubleValue() - prefs::DEFAULT_MARGIN).abs() < 0.5);

        if self.polish_reset.state() == NSControlStateValueOn {
            self.polish_reset.setState(NSControlStateValueOff);
            self.polish_prompt
                .setString(&NSString::from_str(voi_core::polish::DEFAULT_PROMPT));
        }
        self.polish_reset.setHidden(voi_core::polish::own_prompt(&self.polish_prompt.string().to_string()).is_none());

        let terms = prefs::parse_list(&self.context.string().to_string());
        let used = terms.iter().map(|t| t.chars().count() + 2).sum::<usize>();
        self.count.setStringValue(&NSString::from_str(&format!(
            "{} term{} · {used} of about {} characters",
            terms.len(),
            if terms.len() == 1 { "" } else { "s" },
            prefs::MAX_CONTEXT_CHARS
        )));
        let color = if used > prefs::MAX_CONTEXT_CHARS {
            NSColor::systemRedColor()
        } else {
            NSColor::secondaryLabelColor()
        };
        self.count.setTextColor(Some(&color));
    }

    /// What the controls currently say, as a [`Prefs`].
    fn snapshot(&self) -> Prefs {
        let mut now = self.last.borrow().clone().unwrap_or_else(prefs::load);
        now.languages = prefs::parse_list(&self.languages.stringValue().to_string())
            .iter()
            .map(|item| prefs::language_code(item))
            .collect();
        now.terms = prefs::parse_list(&self.context.string().to_string());
        now.microphone = self.chosen_microphone();
        now.dictation_mode = if self.mode.indexOfSelectedItem() == 1 {
            DictationMode::Toggle
        } else {
            DictationMode::PushToTalk
        };
        now.dictation_spot = self.spot.chosen();
        now.dictation_follow_pointer = self.follow.state() == NSControlStateValueOn;
        let key = self.hotkey.indexOfSelectedItem().max(0) as usize;
        now.dictation_key = *DictationKey::ALL.get(key).unwrap_or(&DictationKey::default());
        now.dictation_margin = self.margin.doubleValue();
        now.sounds = self.sounds.state() == NSControlStateValueOn;
        now.polish = self.polish.state() == NSControlStateValueOn;
        now.polish_prompt = voi_core::polish::own_prompt(&self.polish_prompt.string().to_string());
        now
    }

    /// Write anything that changed since the last look. Returns what to say
    /// about it, or `None` when there was nothing to do — which is the usual
    /// answer, several times a second.
    ///
    /// Called from the frame loop rather than from each control's action, so
    /// there is no way to add a control and forget to wire it up: whatever the
    /// panel says is what gets saved.
    pub fn autosave(&self) -> Option<String> {
        if !self.open() {
            return None;
        }
        // The microphones as they are now, not as they were when the window
        // opened: a headset plugged in, or the default switched in System
        // Settings, shows up here at once. The choice stays what it was.
        if voi_audio::watch::inputs_changed() {
            let chosen = self.chosen_microphone();
            self.fill_microphones(chosen.as_deref());
        }
        self.tidy();

        // The key first, and only when the cursor has left it. Saving as you
        // type would put half a key in the file, and half a key is a key that
        // does not work.
        if self.key.currentEditor().is_none() {
            let typed = self.key.stringValue().to_string();
            // Clearing the box is not how anybody asks to lose their key.
            if !typed.trim().is_empty() && Some(typed.clone()) != *self.key_seen.borrow() {
                if let Err(e) = voi_core::save_api_key(&typed) {
                    return Some(format!("Could not save the key: {e}"));
                }
                *self.key_seen.borrow_mut() = Some(typed);
                return Some("Key saved.".to_string());
            }
        }

        // The OpenRouter key the same way, then asked about: a key that
        // does not work only shows otherwise as dictations pasted unpolished.
        let answered = self.polish_key_check.borrow_mut().as_mut().and_then(|rx| rx.try_recv().ok());
        if let Some(result) = answered {
            *self.polish_key_check.borrow_mut() = None;
            return Some(voi_core::polish::key_verdict(&result));
        }
        if self.polish_key.currentEditor().is_none() {
            let typed = self.polish_key.stringValue().to_string();
            if !typed.trim().is_empty() && Some(typed.clone()) != *self.polish_key_seen.borrow() {
                let key = match voi_core::polish::save_key(&typed) {
                    Ok(key) => key,
                    Err(e) => return Some(format!("Could not save the OpenRouter key: {e}")),
                };
                // What was kept, so the field shows the one key it holds.
                self.polish_key.setStringValue(&NSString::from_str(&key));
                *self.polish_key_seen.borrow_mut() = Some(key.clone());
                let (tx, rx) = tokio::sync::oneshot::channel();
                crate::engine::runtime().spawn(async move {
                    let _ = tx.send(voi_core::polish::check_key(&key).await);
                });
                *self.polish_key_check.borrow_mut() = Some(rx);
                return Some("OpenRouter key saved; checking it…".to_string());
            }
        }

        if let Some(said) = self.launch_at_login() {
            return Some(said);
        }

        let now = self.snapshot();
        if self.last.borrow().as_ref() == Some(&now) {
            return None;
        }

        let count = now.terms.iter().map(|t| t.chars().count() + 2).sum::<usize>();
        if count > prefs::MAX_CONTEXT_CHARS {
            return Some(format!(
                "The dictionary is {count} characters; Soniox takes about {}. Not saved.",
                prefs::MAX_CONTEXT_CHARS
            ));
        }

        match prefs::save(&now) {
            Ok(()) => {
                let receipt = Self::confirmation(&now);
                *self.last.borrow_mut() = Some(now);
                Some(receipt)
            }
            Err(e) => Some(format!("Could not save: {e}")),
        }
    }

    /// Tell macOS when the launch switch has moved, and say what it made of
    /// it. A refusal puts the switch back where macOS has it, so the window
    /// never shows a setting that did not take.
    fn launch_at_login(&self) -> Option<String> {
        use crate::mac::login::Status;
        let wanted = self.launch.state() == NSControlStateValueOn;
        if wanted == self.launch_seen.get() {
            return None;
        }
        let said = match crate::mac::login::set(wanted) {
            Ok(Status::On) => "Voi will launch at login.".to_string(),
            Ok(Status::Off) => "Voi will not launch at login.".to_string(),
            Ok(Status::NeedsApproval) => "Allow Voi in System Settings ▸ General ▸ Login Items \
                 to finish turning on launch at login."
                .to_string(),
            Ok(Status::Unavailable) => "This Mac has no Login Items service.".to_string(),
            Err(e) => format!("Could not change launch at login: {e}."),
        };
        let now = crate::mac::login::status().wanted();
        self.launch.setState(if now { NSControlStateValueOn } else { NSControlStateValueOff });
        self.launch_seen.set(now);
        Some(said)
    }

    /// What was actually stored, said back. Reading it out is the only way to
    /// know a control took: "Saved" on its own is a claim, not a receipt.
    fn confirmation(saved: &Prefs) -> String {
        let languages = if saved.languages.is_empty() {
            "any language".to_string()
        } else {
            prefs::join_list(&saved.languages)
        };
        format!(
            "Saved: {languages}, {} term{}, {}, {} {}, {:.0}pt in, sound {}, polish {}.",
            saved.terms.len(),
            if saved.terms.len() == 1 { "" } else { "s" },
            saved.microphone.as_deref().unwrap_or("default microphone"),
            saved.dictation_key.label(),
            if saved.dictation_follow_pointer {
                "beside the pointer".to_string()
            } else {
                saved.dictation_spot.label().to_lowercase()
            },
            saved.dictation_margin,
            if saved.sounds { "on" } else { "off" },
            match (saved.polish, saved.polish_prompt.is_some()) {
                (false, _) => "off",
                (true, false) => "on",
                (true, true) => "on, own instructions",
            }
        )
    }

    pub fn report(&self, message: &str) {
        for status in &self.status {
            status.setStringValue(&NSString::from_str(message));
        }
    }
}


/// "1 term", "50 terms".
fn terms_word(n: usize) -> String {
    format!("{n} term{}", if n == 1 { "" } else { "s" })
}

/// `Voi --check-dictionary`: the dictionary's way out and back in, on the
/// saved dictionary, with nothing on screen, the clipboard left alone and
/// nothing written. Prints counts only, never the words.
///
/// Copy puts it on a private pasteboard; a plain-text editor (an NSTextView
/// that is never shown) pastes it, and that text, split the way Voi Mobile
/// splits it, must be the saved list. ⌘C is checked the same way: the Edit
/// menu's Copy sends `copy:`, which writes the selection like this. Paste
/// List into an empty dictionary must give the list back, and a second time
/// must add nothing.
pub fn check_dictionary(mtm: MainThreadMarker) -> bool {
    let saved = prefs::load().terms;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        println!("{} {what}", if good { "ok  " } else { "FAIL" });
        ok &= good;
    };
    println!("{} saved", terms_word(saved.len()));

    let settings = Settings::new(mtm);
    settings.context.setString(&NSString::from_str(&prefs::join_list(&saved)));

    // Copy, then pasted into a plain-text editor.
    let board = NSPasteboard::pasteboardWithUniqueName();
    let copied = settings.copy_dictionary(&board);
    check(&format!("Copy took {}", terms_word(copied)), copied == saved.len());
    let editor: Retained<NSTextView> = unsafe {
        msg_send![NSTextView::alloc(mtm), initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(400.0, 400.0))]
    };
    editor.setRichText(false);
    check("the editor took the paste", editor.readSelectionFromPasteboard(&board));
    let text = editor.string().to_string();
    check("one line", !text.contains(['\n', '\r']));
    let split: Vec<String> = text
        .split([',', ';', '\n', '\r'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
        .collect();
    check(
        &format!("split as Voi Mobile does: {}, same as saved", terms_word(split.len())),
        split == saved,
    );

    // ⌘C: the Edit menu has it, and the selection copies whole.
    let menu = crate::mac::edit_menu(mtm);
    let routed = menu.itemArray().iter().filter_map(|item| item.submenu()).any(|edit| {
        edit.itemArray().iter().any(|item| {
            item.action() == Some(sel!(copy:)) && item.keyEquivalent().to_string() == "c"
        })
    });
    check("the Edit menu sends ⌘C to the text as copy:", routed);
    unsafe { settings.context.selectAll(None) };
    let selection = NSPasteboard::pasteboardWithUniqueName();
    // What `copy:` does: the selection, in the types the text view writes.
    let types = settings.context.writablePasteboardTypes();
    let wrote = settings.context.writeSelectionToPasteboard_types(&selection, &types);
    let selected = selection
        .stringForType(unsafe { NSPasteboardTypeString })
        .map(|s| prefs::parse_list(&s.to_string()))
        .unwrap_or_default();
    check("⌘C on the whole list copies every word", wrote && selected == saved);
    if let Some(first) = saved.first() {
        let length = first.encode_utf16().count();
        settings.context.setSelectedRange(objc2_foundation::NSRange::new(0, length));
        let part = NSPasteboard::pasteboardWithUniqueName();
        settings.context.writeSelectionToPasteboard_types(&part, &types);
        let got = part.stringForType(unsafe { NSPasteboardTypeString }).map(|s| s.to_string());
        check("⌘C on one word copies that word", got.as_deref() == Some(first.as_str()));
    }

    // Paste List, into an empty dictionary and then again.
    settings.context.setString(ns_string!(""));
    let first = settings.paste_list(&board);
    let back = prefs::parse_list(&settings.context.string().to_string());
    check(&format!("Paste List added {}", terms_word(first.0)), first == (saved.len(), 0) && back == saved);
    let again = settings.paste_list(&board);
    check("Paste List again added nothing", again == (0, saved.len()));
    check("nothing saved", prefs::load().terms == saved);

    // The two buttons sit between the box and the footer, clear of the count.
    let (copy, paste, count) = (settings.copy.frame(), settings.paste.frame(), settings.count.frame());
    let box_bottom = FOOTER + 26.0;
    let apart = |a: NSRect, b: NSRect| {
        a.origin.x + a.size.width <= b.origin.x || b.origin.x + b.size.width <= a.origin.x
    };
    let fits = |r: NSRect| r.origin.y >= FOOTER - 4.0 && r.origin.y + r.size.height <= box_bottom + 4.0;
    check(
        &format!(
            "Copy {:.0}×{:.0} and Paste List {:.0}×{:.0} under the box, clear of the count",
            copy.size.width, copy.size.height, paste.size.width, paste.size.height
        ),
        fits(copy) && fits(paste) && apart(copy, paste) && apart(paste, count) && copy.origin.x >= PAD - 6.0,
    );
    ok
}

/// `Voi --check-polish`: the Polish tab's controls come back as set, the
/// reset puts the built-in instructions back, and a dictation sent off to be
/// polished comes back — polished with a working key, as heard with a broken
/// one. Nothing on screen, nothing saved; the phrase is made up.
pub fn check_polish(mtm: MainThreadMarker) -> bool {
    use voi_core::polish;
    let mut ok = true;
    let mut check = |what: &str, good: bool| {
        println!("{} {what}", if good { "ok  " } else { "FAIL" });
        ok &= good;
    };
    let file = prefs::path().ok().and_then(|p| std::fs::read(p).ok());

    let settings = Settings::new(mtm);
    settings.fill();
    let saved = prefs::load();
    check(
        "the switch shows what is saved",
        (settings.polish.state() == NSControlStateValueOn) == saved.polish,
    );
    check(
        "the box shows the instructions in force",
        settings.polish_prompt.string().to_string() == polish::prompt_of(&saved),
    );

    settings.polish.setState(NSControlStateValueOn);
    settings.polish_prompt.setString(ns_string!("Only fix punctuation."));
    settings.tidy();
    let now = settings.snapshot();
    check("switched on, it reads on", now.polish);
    check(
        "own instructions are kept as written",
        now.polish_prompt.as_deref() == Some("Only fix punctuation."),
    );
    check("and Reset shows up", !settings.polish_reset.isHidden());
    // That both survive the settings file is voi-core's
    // prefs_survive_being_written_and_read.

    settings.polish_reset.setState(NSControlStateValueOn);
    settings.tidy();
    check(
        "Reset puts Voi's own instructions back",
        settings.polish_prompt.string().to_string() == polish::DEFAULT_PROMPT,
    );
    check("and is stored as no instructions of one's own", settings.snapshot().polish_prompt.is_none());
    check("and hides itself", settings.polish_reset.isHidden());
    settings.polish.setState(NSControlStateValueOff);
    check("switched off, it reads off", !settings.snapshot().polish);

    let raw = "ну короче давай завтра о третій ні о четвертій созвонимось";
    let system = polish::system_message(polish::DEFAULT_PROMPT, &[]);
    let wait = |mut pending: polish::Pending| {
        let started = std::time::Instant::now();
        loop {
            if let Some(text) = pending.poll() {
                return (text, started.elapsed());
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let runtime = crate::engine::runtime().handle();
    let (back, took) = wait(polish::Pending::start(runtime, "sk-or-not-a-key".into(), system.clone(), raw.into()));
    check(
        &format!("a broken key pastes it as heard, after {} ms", took.as_millis()),
        back == raw && took < polish::TIMEOUT + std::time::Duration::from_millis(500),
    );
    let verdict = runtime.block_on(polish::check_key("sk-or-v1-not-a-key"));
    check(
        "a broken key is called rejected in Settings",
        polish::key_verdict(&verdict).starts_with("OpenRouter rejected"),
    );
    match polish::find_key().or_else(|| std::env::var(polish::KEY_NAME).ok()) {
        Some(key) => {
            let verdict = runtime.block_on(polish::check_key(&key));
            check("the saved key is one OpenRouter knows", verdict.is_ok());
            let (back, took) = wait(polish::Pending::start(runtime, key, system, raw.into()));
            check(
                &format!("a working key polishes it, in {} ms", took.as_millis()),
                back != raw && back.contains("четвертій") && !back.contains("третій") && !back.contains("короче"),
            );
        }
        None => println!("skip no OpenRouter key: the live polish was not tried"),
    }

    let after = prefs::path().ok().and_then(|p| std::fs::read(p).ok());
    check("nothing was saved", after == file);
    ok
}
