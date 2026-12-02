//! Dart & `pubspec.yaml` lexer, semantic token generator, runnable/directive
//! scanner, and folding range detector.

use crate::{LineIndex, TextPos, TextSpan, utf16_len};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticKind {
    Namespace,
    Type,
    Class,
    Enum,
    Interface,
    Struct,
    TypeParameter,
    Parameter,
    Variable,
    Property,
    EnumMember,
    Event,
    Function,
    Method,
    Macro,
    Keyword,
    Modifier,
    Comment,
    String,
    Number,
    Regexp,
    Operator,
    Decorator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticMod {
    Declaration,
    Definition,
    Readonly,
    Static,
    Deprecated,
    Abstract,
    Async,
    Documentation,
    DefaultLibrary,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DartToken {
    pub span: TextSpan,
    pub kind: SemanticKind,
    pub modifiers: Vec<SemanticMod>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunnableKind {
    Main,
    Test,
    TestWidget,
    Group,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnableEntry {
    pub line: u32,
    pub kind: RunnableKind,
    pub label: String,
    pub test_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectiveLink {
    pub kind: &'static str,
    pub uri: String,
    pub span: TextSpan,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DartFoldKind {
    Imports,
    Comment,
    Region,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DartFold {
    pub start_line: u32,
    pub end_line: u32,
    pub kind: DartFoldKind,
}

const DART_KEYWORDS: &[&str] = &[
    "abstract", "as", "assert", "async", "await", "base", "break", "case", "catch", "class",
    "const", "continue", "covariant", "default", "deferred", "do", "dynamic", "else", "enum",
    "export", "extends", "extension", "external", "factory", "false", "final", "finally", "for",
    "Function", "get", "hide", "if", "implements", "import", "in", "interface", "is", "late",
    "library", "mixin", "new", "null", "on", "operator", "part", "required", "rethrow", "return",
    "sealed", "set", "show", "static", "super", "switch", "sync", "this", "throw", "true", "try",
    "typedef", "var", "void", "when", "while", "with", "yield",
];

const DART_CORE_TYPES: &[&str] = &[
    "bool", "double", "int", "num", "String", "dynamic", "Object", "Never", "Null", "Future",
    "FutureOr", "Stream", "Iterable", "Iterator", "List", "Set", "Map", "Symbol", "Type",
    "Record", "Enum", "Duration", "DateTime", "Uri", "RegExp", "Pattern", "Match", "Error",
    "Exception", "StackTrace", "Comparable", "Sink", "Completer", "BigInt", "Runes", "Uint8List",
    "ByteData",
];

const FLUTTER_TYPES: &[&str] = &[
    "Widget", "StatelessWidget", "StatefulWidget", "State", "InheritedWidget", "InheritedNotifier",
    "BuildContext", "Key", "GlobalKey", "ValueKey", "ObjectKey", "UniqueKey", "Color", "Colors",
    "CupertinoColors", "Icons", "CupertinoIcons", "IconData", "TextStyle", "EdgeInsets",
    "EdgeInsetsDirectional", "Alignment", "BoxDecoration", "BorderRadius", "Border", "BoxShadow",
    "Text", "RichText", "Icon", "Image", "Container", "SizedBox", "Padding", "Center", "Align",
    "Column", "Row", "Flex", "Expanded", "Flexible", "Spacer", "Stack", "Positioned", "Wrap",
    "ListView", "GridView", "SingleChildScrollView", "CustomScrollView", "SliverList", "Scaffold",
    "AppBar", "BottomNavigationBar", "NavigationBar", "FloatingActionButton", "Drawer",
    "MaterialApp", "CupertinoApp", "Theme", "ThemeData", "ColorScheme", "MediaQuery", "Navigator",
    "Builder", "LayoutBuilder", "StatefulBuilder", "FutureBuilder", "StreamBuilder", "ValueListenableBuilder",
    "AnimatedBuilder", "GestureDetector", "InkWell", "ElevatedButton", "TextButton", "OutlinedButton",
    "IconButton", "TextField", "TextFormField", "Form", "Card", "Divider", "CircularProgressIndicator",
    "TickerProviderStateMixin", "SingleTickerProviderStateMixin", "AnimationController", "Animation",
    "ChangeNotifier", "ValueNotifier", "FocusNode", "ScrollController", "TextEditingController",
    "WidgetTester",
];

#[derive(Clone, Copy)]
enum OverlayMode {
    Dart { highlight_calls: bool },
    Flutter,
}

/// Emits non-clobbering Dart overlay tokens alongside `dart language-server`:
/// - `[SymbolRef]` links inside `///` doc comments
/// - When `highlight_calls` is true: function/method declarations and calls
///   (including generic calls like `readList<String>(...)` and static/dot calls
///   like `IcaModelOption.fromJson(...)`)
pub fn dart_overlay_semantic_tokens(text: &str, highlight_calls: bool) -> Vec<DartToken> {
    scan_overlay_tokens(text, OverlayMode::Dart { highlight_calls })
}

/// Emits non-clobbering Flutter overlay tokens alongside `dart language-server`:
/// - `Colors.*`, `CupertinoColors.*`, `Icons.*`, `CupertinoIcons.*` enum members
/// - Core Flutter framework/widget types (`StatelessWidget`, `BuildContext`, etc.)
pub fn flutter_overlay_semantic_tokens(text: &str) -> Vec<DartToken> {
    scan_overlay_tokens(text, OverlayMode::Flutter)
}

fn scan_overlay_tokens(text: &str, mode: OverlayMode) -> Vec<DartToken> {
    let idx = LineIndex::new(text);
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut prev_word: Option<String> = None;
    let mut prev_was_dot = false;
    let mut delims: Vec<u8> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment or doc comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            let is_doc = bytes.get(i + 2) == Some(&b'/') && bytes.get(i + 3) != Some(&b'/');
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if matches!(mode, OverlayMode::Dart { .. }) && is_doc {
                emit_doc_comment_refs(&idx, text, start, i, &mut tokens);
            }
            prev_was_dot = false;
            continue;
        }

        // Block comment (Dart supports nested /* ... */)
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            prev_was_dot = false;
            continue;
        }

        // Raw string: r'...' / r"..." / r'''...''' / r"""..."""
        if b == b'r' && matches!(bytes.get(i + 1), Some(b'\'' | b'"')) {
            i = scan_string(bytes, i + 1, bytes[i + 1], true);
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Standard string
        if b == b'\'' || b == b'"' {
            i = scan_string(bytes, i, b, false);
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // @annotation
        if b == b'@' {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            if matches!(mode, OverlayMode::Dart { .. }) && i > start + 1 {
                tokens.push(DartToken {
                    span: idx.span(text, start, i),
                    kind: SemanticKind::Decorator,
                    modifiers: Vec::new(),
                });
            }
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            i = skip_number(bytes, i);
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Identifiers
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let word = &text[start..i];
            match mode {
                OverlayMode::Dart { highlight_calls } => {
                    let starts_lower_or_underscore = word
                        .bytes()
                        .next()
                        .is_some_and(|c| c.is_ascii_lowercase() || c == b'_');
                    if !prev_was_dot
                        && delims.last() == Some(&b'(')
                        && bytes.get(i) == Some(&b':')
                        && starts_lower_or_underscore
                        && !DART_KEYWORDS.contains(&word)
                    {
                        tokens.push(DartToken {
                            span: idx.span(text, start, i),
                            kind: SemanticKind::Parameter,
                            modifiers: vec![SemanticMod::DefaultLibrary],
                        });
                    } else if !prev_was_dot
                        && DART_CORE_TYPES.contains(&word)
                        && next_non_ws_byte(bytes, i) != Some(b':')
                    {
                        tokens.push(DartToken {
                            span: idx.span(text, start, i),
                            kind: SemanticKind::Type,
                            modifiers: vec![SemanticMod::DefaultLibrary],
                        });
                    } else if highlight_calls
                        && starts_lower_or_underscore
                        && !DART_KEYWORDS.contains(&word)
                        && is_followed_by_call_parens(bytes, i)
                    {
                        if prev_was_dot {
                            let mut mods = vec![SemanticMod::Declaration];
                            if prev_word
                                .as_deref()
                                .and_then(|w| w.bytes().next())
                                .is_some_and(|c| c.is_ascii_uppercase())
                            {
                                mods.push(SemanticMod::Static);
                            }
                            tokens.push(DartToken {
                                span: idx.span(text, start, i),
                                kind: SemanticKind::Method,
                                modifiers: mods,
                            });
                        } else {
                            tokens.push(DartToken {
                                span: idx.span(text, start, i),
                                kind: SemanticKind::Function,
                                modifiers: vec![SemanticMod::Declaration],
                            });
                        }
                    }
                }
                OverlayMode::Flutter => {
                    if prev_was_dot {
                        if matches!(
                            prev_word.as_deref(),
                            Some("Colors" | "CupertinoColors" | "Icons" | "CupertinoIcons")
                        ) {
                            tokens.push(DartToken {
                                span: idx.span(text, start, i),
                                kind: SemanticKind::EnumMember,
                                modifiers: vec![SemanticMod::Static, SemanticMod::Readonly],
                            });
                        }
                    } else if FLUTTER_TYPES.contains(&word) {
                        tokens.push(DartToken {
                            span: idx.span(text, start, i),
                            kind: SemanticKind::Class,
                            modifiers: vec![SemanticMod::DefaultLibrary],
                        });
                    }
                }
            }
            prev_word = Some(word.to_owned());
            prev_was_dot = false;
            continue;
        }

        match b {
            b'(' | b'{' | b'[' => delims.push(b),
            b')' | b'}' | b']' => {
                delims.pop();
            }
            _ => {}
        }
        prev_was_dot = b == b'.';
        if !prev_was_dot {
            prev_word = None;
        }
        i += 1;
    }

    tokens
}

fn skip_number(bytes: &[u8], mut i: usize) -> usize {
    let len = bytes.len();
    if bytes[i] == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
        i += 2;
        while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
            i += 1;
        }
        return i;
    }
    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
        i += 1;
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
            i += 1;
        }
    }
    i
}

/// Returns `true` if `bytes[i..]` begins with optional whitespace followed by `(`
/// or balanced Dart type arguments `<...>` followed by `(`.
pub(crate) fn is_followed_by_call_parens(bytes: &[u8], mut i: usize) -> bool {
    let len = bytes.len();
    while i < len && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    match bytes.get(i) {
        Some(b'(') => true,
        Some(b'<') => {
            let mut depth = 1usize;
            i += 1;
            while i < len && depth > 0 {
                let b = bytes[i];
                match b {
                    b'<' => depth += 1,
                    b'>' => depth -= 1,
                    c if c.is_ascii_alphanumeric()
                        || matches!(c, b'_' | b'.' | b',' | b'?' | b' ' | b'\t' | b'\r' | b'\n') => {}
                    _ => return false,
                }
                i += 1;
            }
            if depth != 0 {
                return false;
            }
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            bytes.get(i) == Some(&b'(')
        }
        _ => false,
    }
}

#[derive(Clone, Copy)]
pub struct HighlightProfile {
    pub flutter_aware: bool,
}

impl HighlightProfile {
    pub const DART: Self = Self { flutter_aware: false };
    pub const FLUTTER: Self = Self { flutter_aware: true };
}

/// Produces full-file lexical semantic tokens for Dart source code (used in offline/standalone contexts).
pub fn dart_semantic_tokens(text: &str, profile: HighlightProfile) -> Vec<DartToken> {
    let idx = LineIndex::new(text);
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut tokens = Vec::new();
    let mut prev_word: Option<String> = None;
    let mut prev_was_dot = false;

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Line comment or doc comment
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let start = i;
            let is_doc = bytes.get(i + 2) == Some(&b'/') && bytes.get(i + 3) != Some(&b'/');
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            if is_doc {
                emit_doc_comment(&idx, text, start, i, &mut tokens);
            } else {
                tokens.push(DartToken {
                    span: idx.span(text, start, i),
                    kind: SemanticKind::Comment,
                    modifiers: Vec::new(),
                });
            }
            prev_was_dot = false;
            continue;
        }

        // Block comment (Dart supports nested /* ... */)
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let is_doc = bytes.get(i + 2) == Some(&b'*') && bytes.get(i + 3) != Some(&b'/');
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            let modifiers = if is_doc { vec![SemanticMod::Documentation] } else { Vec::new() };
            push_multiline_token(&idx, text, start, i, SemanticKind::Comment, &modifiers, &mut tokens);
            prev_was_dot = false;
            continue;
        }

        // Raw string: r'...' / r"..." / r'''...''' / r"""..."""
        if b == b'r' && matches!(bytes.get(i + 1), Some(b'\'' | b'"')) {
            let start = i;
            let quote = bytes[i + 1];
            let end = scan_string(bytes, i + 1, quote, true);
            push_multiline_token(&idx, text, start, end, SemanticKind::String, &[], &mut tokens);
            i = end;
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Standard string with interpolation
        if b == b'\'' || b == b'"' {
            let start = i;
            let end = scan_string(bytes, i, b, false);
            push_multiline_token(&idx, text, start, end, SemanticKind::String, &[], &mut tokens);
            i = end;
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // @annotation
        if b == b'@' {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            if i > start + 1 {
                tokens.push(DartToken {
                    span: idx.span(text, start, i),
                    kind: SemanticKind::Decorator,
                    modifiers: Vec::new(),
                });
            }
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Numbers
        if b.is_ascii_digit() {
            let start = i;
            if b == b'0' && matches!(bytes.get(i + 1), Some(b'x' | b'X')) {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    i += 1;
                    if matches!(bytes.get(i), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
            }
            tokens.push(DartToken {
                span: idx.span(text, start, i),
                kind: SemanticKind::Number,
                modifiers: Vec::new(),
            });
            prev_was_dot = false;
            prev_word = None;
            continue;
        }

        // Identifiers & keywords
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let word = &text[start..i];
            let next_non_ws = next_non_ws_byte(bytes, i);
            let (kind, modifiers) = classify_word(
                word,
                prev_word.as_deref(),
                prev_was_dot,
                next_non_ws,
                profile,
            );
            if let Some(kind) = kind {
                tokens.push(DartToken {
                    span: idx.span(text, start, i),
                    kind,
                    modifiers,
                });
            }
            prev_word = Some(word.to_owned());
            prev_was_dot = false;
            continue;
        }

        prev_was_dot = b == b'.';
        if !prev_was_dot {
            prev_word = None;
        }
        i += 1;
    }

    tokens
}

fn classify_word(
    word: &str,
    prev_word: Option<&str>,
    prev_was_dot: bool,
    next_non_ws: Option<u8>,
    profile: HighlightProfile,
) -> (Option<SemanticKind>, Vec<SemanticMod>) {
    if DART_KEYWORDS.contains(&word) {
        let is_modifier = matches!(
            word,
            "abstract" | "async" | "base" | "const" | "covariant" | "external" | "final"
                | "interface" | "late" | "override" | "required" | "sealed" | "static" | "sync"
        );
        let mut mods = Vec::new();
        if word == "async" || word == "await" || word == "sync" {
            mods.push(SemanticMod::Async);
        }
        return (
            Some(if is_modifier { SemanticKind::Modifier } else { SemanticKind::Keyword }),
            mods,
        );
    }

    if prev_was_dot {
        if next_non_ws == Some(b'(') {
            return (Some(SemanticKind::Method), Vec::new());
        }
        if matches!(prev_word, Some("Colors" | "CupertinoColors" | "Icons" | "CupertinoIcons")) {
            return (Some(SemanticKind::EnumMember), vec![SemanticMod::Static, SemanticMod::Readonly]);
        }
        return (Some(SemanticKind::Property), Vec::new());
    }

    if next_non_ws == Some(b':') && word.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_') {
        return (Some(SemanticKind::Parameter), Vec::new());
    }

    if profile.flutter_aware && FLUTTER_TYPES.contains(&word) {
        return (Some(SemanticKind::Class), vec![SemanticMod::DefaultLibrary]);
    }

    if DART_CORE_TYPES.contains(&word) {
        return (Some(SemanticKind::Type), vec![SemanticMod::DefaultLibrary]);
    }

    if word.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
        if word.len() > 1 && word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
            return (Some(SemanticKind::EnumMember), vec![SemanticMod::Readonly, SemanticMod::Static]);
        }
        return (Some(SemanticKind::Class), Vec::new());
    }

    if matches!(
        prev_word,
        Some("class" | "mixin" | "enum" | "typedef" | "extension" | "extends" | "implements" | "with")
    ) {
        return (Some(SemanticKind::Class), vec![SemanticMod::Declaration]);
    }

    if next_non_ws == Some(b'(') {
        return (Some(SemanticKind::Function), Vec::new());
    }

    if word.starts_with('k') && word.as_bytes().get(1).is_some_and(u8::is_ascii_uppercase) {
        return (Some(SemanticKind::Variable), vec![SemanticMod::Readonly]);
    }

    (None, Vec::new())
}

/// Semantic highlighting for `pubspec.yaml` and `analysis_options.yaml`.
pub fn pubspec_semantic_tokens(text: &str) -> Vec<DartToken> {
    let mut tokens = Vec::new();
    for (line_num, raw_line) in text.split('\n').enumerate() {
        let line_u32 = line_num as u32;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            let col = utf16_len(&line[..indent]);
            tokens.push(DartToken {
                span: TextSpan::new(TextPos::new(line_u32, col), TextPos::new(line_u32, col + utf16_len(trimmed))),
                kind: SemanticKind::Comment,
                modifiers: Vec::new(),
            });
            continue;
        }
        if let Some(colon) = trimmed.find(':')
            && !trimmed.starts_with('-')
        {
            let key = trimmed[..colon].trim_end();
            let key_col = utf16_len(&line[..indent]);
            let kind = if indent == 0 {
                SemanticKind::Namespace
            } else if matches!(key, "sdk" | "path" | "git" | "url" | "ref" | "version" | "asset" | "family") {
                SemanticKind::Keyword
            } else {
                SemanticKind::Property
            };
            tokens.push(DartToken {
                span: TextSpan::new(TextPos::new(line_u32, key_col), TextPos::new(line_u32, key_col + utf16_len(key))),
                kind,
                modifiers: Vec::new(),
            });
            let after = &trimmed[colon + 1..];
            let val_trimmed = after.trim();
            if !val_trimmed.is_empty() && !val_trimmed.starts_with('#') {
                let ws = after.len() - after.trim_start().len();
                let val_byte = indent + colon + 1 + ws;
                let val_no_comment = val_trimmed.split(" #").next().unwrap_or(val_trimmed).trim_end();
                let val_col = utf16_len(&line[..val_byte]);
                let vkind = if val_no_comment == "true" || val_no_comment == "false" {
                    SemanticKind::Keyword
                } else {
                    SemanticKind::String
                };
                tokens.push(DartToken {
                    span: TextSpan::new(
                        TextPos::new(line_u32, val_col),
                        TextPos::new(line_u32, val_col + utf16_len(val_no_comment)),
                    ),
                    kind: vkind,
                    modifiers: Vec::new(),
                });
            }
        }
    }
    tokens
}

/// Finds `main(...)`, `test(...)`, `testWidgets(...)`, and `group(...)` runnable declarations.
pub fn find_runnables(text: &str) -> Vec<RunnableEntry> {
    let mut entries = Vec::new();
    for (line_num, raw_line) in text.split('\n').enumerate() {
        let line_u32 = line_num as u32;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with("/*") {
            continue;
        }
        if is_main_declaration(trimmed) {
            entries.push(RunnableEntry {
                line: line_u32,
                kind: RunnableKind::Main,
                label: "Run main()".into(),
                test_name: None,
            });
            continue;
        }
        for (prefix, kind) in [
            ("testWidgets(", RunnableKind::TestWidget),
            ("test(", RunnableKind::Test),
            ("group(", RunnableKind::Group),
        ] {
            if let Some(rest) = trimmed.strip_prefix(prefix)
                && let Some(name) = extract_first_string_arg(rest)
            {
                let label = match kind {
                    RunnableKind::TestWidget => format!("Run widget test '{name}'"),
                    RunnableKind::Test => format!("Run test '{name}'"),
                    RunnableKind::Group => format!("Run group '{name}'"),
                    RunnableKind::Main => "Run main()".into(),
                };
                entries.push(RunnableEntry {
                    line: line_u32,
                    kind,
                    label,
                    test_name: Some(name),
                });
                break;
            }
        }
    }
    entries
}

/// Finds `import`, `export`, and `part` directive string spans.
pub fn find_directives(text: &str) -> Vec<DirectiveLink> {
    let mut links = Vec::new();
    for (line_num, raw_line) in text.split('\n').enumerate() {
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_start();
        for kw in ["import ", "export ", "part "] {
            if let Some(after) = trimmed.strip_prefix(kw) {
                let rest = after.trim_start();
                if rest.starts_with("of ") {
                    continue;
                }
                if let Some((uri, q_start, q_end)) = quoted_literal_in_line(line) {
                    let start_col = utf16_len(&line[..q_start]);
                    let end_col = utf16_len(&line[..q_end]);
                    links.push(DirectiveLink {
                        kind: kw.trim(),
                        uri: uri.to_owned(),
                        span: TextSpan::new(
                            TextPos::new(line_num as u32, start_col),
                            TextPos::new(line_num as u32, end_col),
                        ),
                    });
                }
                break;
            }
        }
    }
    links
}

/// Finds import blocks, `// region ... // endregion` blocks, and multi-line comment blocks.
pub fn find_fold_ranges(text: &str) -> Vec<DartFold> {
    let mut folds = Vec::new();
    let lines: Vec<&str> = text.split('\n').collect();
    let mut import_start: Option<u32> = None;
    let mut import_end: u32 = 0;
    let mut region_stack: Vec<u32> = Vec::new();
    let mut doc_start: Option<u32> = None;
    let mut doc_end: u32 = 0;

    for (idx, raw) in lines.iter().enumerate() {
        let line_u32 = idx as u32;
        let trimmed = raw.trim();
        let is_directive = trimmed.starts_with("import ") || trimmed.starts_with("export ") || trimmed.starts_with("part ");
        if is_directive {
            if import_start.is_none() {
                import_start = Some(line_u32);
            }
            import_end = line_u32;
        } else if !trimmed.is_empty()
            && let Some(start) = import_start.take()
            && import_end > start
        {
            folds.push(DartFold {
                start_line: start,
                end_line: import_end,
                kind: DartFoldKind::Imports,
            });
        }

        if trimmed.starts_with("// region") || trimmed.starts_with("//#region") {
            region_stack.push(line_u32);
        } else if (trimmed.starts_with("// endregion") || trimmed.starts_with("//#endregion"))
            && let Some(start) = region_stack.pop()
            && line_u32 > start
        {
            folds.push(DartFold {
                start_line: start,
                end_line: line_u32,
                kind: DartFoldKind::Region,
            });
        }

        if trimmed.starts_with("///") {
            if doc_start.is_none() {
                doc_start = Some(line_u32);
            }
            doc_end = line_u32;
        } else if let Some(start) = doc_start.take()
            && doc_end > start
        {
            folds.push(DartFold {
                start_line: start,
                end_line: doc_end,
                kind: DartFoldKind::Comment,
            });
        }
    }

    if let Some(start) = import_start
        && import_end > start
    {
        folds.push(DartFold {
            start_line: start,
            end_line: import_end,
            kind: DartFoldKind::Imports,
        });
    }
    if let Some(start) = doc_start
        && doc_end > start
    {
        folds.push(DartFold {
            start_line: start,
            end_line: doc_end,
            kind: DartFoldKind::Comment,
        });
    }
    folds
}

fn emit_doc_comment(idx: &LineIndex, text: &str, start: usize, end: usize, out: &mut Vec<DartToken>) {
    emit_doc_comment_impl(idx, text, start, end, true, out);
}

fn emit_doc_comment_refs(idx: &LineIndex, text: &str, start: usize, end: usize, out: &mut Vec<DartToken>) {
    emit_doc_comment_impl(idx, text, start, end, false, out);
}

fn emit_doc_comment_impl(
    idx: &LineIndex,
    text: &str,
    start: usize,
    end: usize,
    include_text: bool,
    out: &mut Vec<DartToken>,
) {
    let slice = &text[start..end];
    let mut cursor = 0usize;
    while let Some(rel_open) = slice[cursor..].find('[') {
        let open = cursor + rel_open;
        if let Some(rel_close) = slice[open + 1..].find(']') {
            let close = open + 1 + rel_close;
            let inside = &slice[open + 1..close];
            let valid_ref = !inside.is_empty()
                && inside.len() <= 64
                && inside.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'));
            if valid_ref {
                if include_text && open > cursor {
                    out.push(DartToken {
                        span: idx.span(text, start + cursor, start + open),
                        kind: SemanticKind::Comment,
                        modifiers: vec![SemanticMod::Documentation],
                    });
                }
                out.push(DartToken {
                    span: idx.span(text, start + open + 1, start + close),
                    kind: SemanticKind::Type,
                    modifiers: vec![SemanticMod::Documentation],
                });
                cursor = close + 1;
                continue;
            }
        }
        break;
    }
    if include_text && cursor < slice.len() {
        out.push(DartToken {
            span: idx.span(text, start + cursor, end),
            kind: SemanticKind::Comment,
            modifiers: vec![SemanticMod::Documentation],
        });
    }
}

fn push_multiline_token(
    idx: &LineIndex,
    text: &str,
    start: usize,
    end: usize,
    kind: SemanticKind,
    modifiers: &[SemanticMod],
    out: &mut Vec<DartToken>,
) {
    let mut seg_start = start;
    for (rel, &b) in text.as_bytes()[start..end].iter().enumerate() {
        if b == b'\n' {
            let abs = start + rel;
            if abs > seg_start {
                out.push(DartToken {
                    span: idx.span(text, seg_start, abs),
                    kind,
                    modifiers: modifiers.to_vec(),
                });
            }
            seg_start = abs + 1;
        }
    }
    if end > seg_start {
        out.push(DartToken {
            span: idx.span(text, seg_start, end),
            kind,
            modifiers: modifiers.to_vec(),
        });
    }
}

fn scan_string(bytes: &[u8], start: usize, quote: u8, raw: bool) -> usize {
    let len = bytes.len();
    let triple = bytes.get(start + 1) == Some(&quote) && bytes.get(start + 2) == Some(&quote);
    let mut i = start + if triple { 3 } else { 1 };
    while i < len {
        let b = bytes[i];
        if !raw && b == b'\\' {
            i = (i + 2).min(len);
            continue;
        }
        if !triple && b == b'\n' {
            return i;
        }
        if b == quote {
            if triple {
                if bytes.get(i + 1) == Some(&quote) && bytes.get(i + 2) == Some(&quote) {
                    return i + 3;
                }
            } else {
                return i + 1;
            }
        }
        i += 1;
    }
    len
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn next_non_ws_byte(bytes: &[u8], mut i: usize) -> Option<u8> {
    while i < bytes.len() {
        if !bytes[i].is_ascii_whitespace() {
            return Some(bytes[i]);
        }
        i += 1;
    }
    None
}

fn is_main_declaration(trimmed: &str) -> bool {
    trimmed.starts_with("void main(")
        || trimmed.starts_with("Future<void> main(")
        || trimmed.starts_with("Future<void> main (")
        || trimmed.starts_with("main(")
}

fn extract_first_string_arg(rest: &str) -> Option<String> {
    let trimmed = rest.trim_start();
    let quote = trimmed.as_bytes().first().copied().filter(|&b| b == b'\'' || b == b'"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in trimmed[1..].chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch as u32 == quote as u32 {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn quoted_literal_in_line(line: &str) -> Option<(&str, usize, usize)> {
    for (idx, b) in line.bytes().enumerate() {
        if (b == b'\'' || b == b'"')
            && let Some(rel_end) = line[idx + 1..].find(b as char)
        {
            let end = idx + 1 + rel_end;
            return Some((&line[idx + 1..end], idx + 1, end));
        }
    }
    None
}

/// Organizes top-of-file contiguous Dart `import` directives into sorted
/// `dart:`, `package:`, and relative groups, deduplicating identical statements.
/// Returns `None` if imports are already organized or if comments are interleaved.
pub fn sort_dart_imports(text: &str) -> Option<(TextSpan, String)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = skip_ws_and_comments_bytes(bytes, 0);

    // Allow an optional `library ...;` directive before imports.
    if bytes[i..].starts_with(b"library")
        && bytes.get(i + 7).is_some_and(|b| b.is_ascii_whitespace() || *b == b';')
        && let Some(semi) = find_directive_end(bytes, i)
    {
        i = skip_ws_and_comments_bytes(bytes, semi + 1);
    }

    if !is_import_keyword_at(bytes, i) {
        return None;
    }

    let block_start = i;
    let mut block_end = i;
    let mut groups: [Vec<(String, String)>; 3] = [Vec::new(), Vec::new(), Vec::new()];

    loop {
        if !is_import_keyword_at(bytes, i) {
            // If another `import` follows a comment, bail instead of deleting comments.
            let after_comments = skip_ws_and_comments_bytes(bytes, i);
            if after_comments > i && is_import_keyword_at(bytes, after_comments) {
                return None;
            }
            break;
        }
        let stmt_start = i;
        let semi = find_directive_end(bytes, stmt_start)?;
        if contains_comment(bytes, stmt_start, semi + 1) {
            return None;
        }
        let stmt_text = text[stmt_start..=semi].trim().to_owned();
        let uri = extract_first_quoted(&stmt_text)?;
        let group_idx = if uri.starts_with("dart:") {
            0
        } else if uri.starts_with("package:") {
            1
        } else {
            2
        };
        groups[group_idx].push((uri, stmt_text));
        block_end = semi + 1;

        i = block_end;
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
    }

    if block_end <= block_start {
        return None;
    }

    let mut sections = Vec::new();
    for group in &mut groups {
        if group.is_empty() {
            continue;
        }
        group.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        group.dedup_by(|a, b| a.1 == b.1);
        let joined: Vec<&str> = group.iter().map(|(_, s)| s.as_str()).collect();
        sections.push(joined.join("\n"));
    }

    let formatted = sections.join("\n\n");
    if formatted == text[block_start..block_end] {
        return None;
    }

    Some((LineIndex::new(text).span(text, block_start, block_end), formatted))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallableBodyKind {
    Declaration,
    Anonymous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArrowDelim {
    Paren,
    Bracket,
    Brace,
    SwitchBrace,
}

/// Converts a single-statement `{ return expr; }` body on `line` to `=> expr;`
/// (or `=> expr` for anonymous functions), or an expression body `=> expr;`
/// on `line` to a `{ return expr; }` block.
pub fn toggle_expression_body(text: &str, line: u32) -> Option<(&'static str, TextSpan, String)> {
    let idx = LineIndex::new(text);
    match (block_to_arrow(text, &idx, line), arrow_to_block(text, &idx, line)) {
        (Some(block_res), Some(arrow_res)) => {
            if arrow_res.1.start >= block_res.1.start && arrow_res.1.end <= block_res.1.end {
                Some(arrow_res)
            } else {
                Some(block_res)
            }
        }
        (Some(block_res), None) => Some(block_res),
        (None, Some(arrow_res)) => Some(arrow_res),
        (None, None) => None,
    }
}

fn block_to_arrow(
    text: &str,
    idx: &LineIndex,
    line: u32,
) -> Option<(&'static str, TextSpan, String)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    let mut candidates: Vec<(usize, usize)> = Vec::new();

    while i < len {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        if b == b'{' {
            stack.push(i);
        } else if b == b'}'
            && let Some(open) = stack.pop()
        {
            let start_line = idx.pos_at(text, open).line;
            let end_line = idx.pos_at(text, i).line;
            if start_line <= line && line <= end_line {
                candidates.push((open, i));
            }
        }
        i += 1;
    }

    for (open, close) in candidates {
        if contains_comment(bytes, open + 1, close) {
            continue;
        }
        let inner = text[open + 1..close].trim();
        let Some(after_ret) = inner.strip_prefix("return") else {
            continue;
        };
        if !after_ret.starts_with(char::is_whitespace) {
            continue;
        }
        let Some(without_semi) = after_ret.trim().strip_suffix(';') else {
            continue;
        };
        let expr = without_semi.trim();
        if expr.is_empty() || has_top_level_semicolon(after_ret.trim()) {
            continue;
        }
        let Some(kind) = classify_callable_body_prefix(text, open) else {
            continue;
        };
        let replacement = match kind {
            CallableBodyKind::Declaration => format!("=> {expr};"),
            CallableBodyKind::Anonymous => {
                if !is_safe_anonymous_arrow_terminator(bytes, close + 1) {
                    continue;
                }
                format!("=> {expr}")
            }
        };
        return Some((
            "Convert to expression body",
            idx.span(text, open, close + 1),
            replacement,
        ));
    }
    None
}

fn arrow_to_block(
    text: &str,
    idx: &LineIndex,
    line: u32,
) -> Option<(&'static str, TextSpan, String)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut delim_stack: Vec<ArrowDelim> = Vec::new();

    while i + 1 < len {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        if b == b'=' && bytes[i + 1] == b'>' {
            let start_line = idx.pos_at(text, i).line;
            if start_line > line {
                break;
            }
            if let Some(kind) = classify_callable_body_prefix(text, i) {
                let bounds = match kind {
                    CallableBodyKind::Declaration => {
                        find_arrow_body_semicolon(bytes, i + 2).map(|semi| (semi, semi + 1))
                    }
                    CallableBodyKind::Anonymous => {
                        if delim_stack.last() == Some(&ArrowDelim::SwitchBrace)
                            && is_switch_arm_head(text, i)
                        {
                            None
                        } else {
                            find_anonymous_arrow_body_end(bytes, i + 2).map(|end| {
                                let mut replace_end = end;
                                while replace_end > i + 2
                                    && matches!(bytes[replace_end - 1], b' ' | b'\t')
                                {
                                    replace_end -= 1;
                                }
                                (end, replace_end)
                            })
                        }
                    }
                };
                if let Some((expr_end, replace_end)) = bounds
                    && !contains_comment(bytes, i, expr_end)
                {
                    let end_line = idx.pos_at(text, expr_end.saturating_sub(1).max(i)).line;
                    if start_line <= line && line <= end_line {
                        let expr = text[i + 2..expr_end].trim();
                        if !expr.is_empty() {
                            let line_start = text[..i].rfind('\n').map(|p| p + 1).unwrap_or(0);
                            let indent: String = text[line_start..i]
                                .chars()
                                .take_while(|c| *c == ' ' || *c == '\t')
                                .collect();
                            let replacement = format!("{{\n{indent}  return {expr};\n{indent}}}");
                            return Some((
                                "Convert to block body",
                                idx.span(text, i, replace_end),
                                replacement,
                            ));
                        }
                    }
                }
            }
            i += 2;
            continue;
        }
        match b {
            b'(' => delim_stack.push(ArrowDelim::Paren),
            b')' => {
                if delim_stack.last() == Some(&ArrowDelim::Paren) {
                    delim_stack.pop();
                }
            }
            b'[' => delim_stack.push(ArrowDelim::Bracket),
            b']' => {
                if delim_stack.last() == Some(&ArrowDelim::Bracket) {
                    delim_stack.pop();
                }
            }
            b'{' => {
                let kind = if is_switch_brace(text, i) {
                    ArrowDelim::SwitchBrace
                } else {
                    ArrowDelim::Brace
                };
                delim_stack.push(kind);
            }
            b'}' => {
                if matches!(
                    delim_stack.last(),
                    Some(ArrowDelim::Brace | ArrowDelim::SwitchBrace)
                ) {
                    delim_stack.pop();
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn mask_comments_and_strings(s: &str) -> String {
    let bytes = s.as_bytes();
    let len = bytes.len();
    let mut out = bytes.to_vec();
    let mut i = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            let mut j = i + 2;
            while j < len && bytes[j] != b'\n' {
                j += 1;
            }
            out[i..j].fill(b' ');
            i = j;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let j = skip_block_comment(bytes, i);
            out[i..j].fill(b' ');
            i = j;
            continue;
        }
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            let end = scan_string(bytes, i, b, raw);
            let inner_end = if end > i + 1 && bytes[end - 1] == b {
                end - 1
            } else {
                end
            };
            if inner_end > i + 1 {
                out[i + 1..inner_end].fill(b' ');
            }
            i = end;
            continue;
        }
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

fn ends_with_word(s: &str, word: &str) -> bool {
    s.strip_suffix(word)
        .is_some_and(|rest| rest.bytes().last().is_none_or(|b| !is_ident_continue(b) && b != b'.'))
}

fn trailing_ident(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut start = bytes.len();
    while start > 0 && is_ident_continue(bytes[start - 1]) {
        start -= 1;
    }
    if start == bytes.len() || !is_ident_start(bytes[start]) {
        return None;
    }
    Some((&s[..start], &s[start..]))
}

fn matching_angle_backwards(bytes: &[u8], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = close;
    loop {
        match bytes[i] {
            b'>' => depth += 1,
            b'<' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            b';' => return None,
            _ => {}
        }
        if i == 0 {
            return None;
        }
        i -= 1;
    }
}

fn is_operator_declaration_prefix(before_paren: &str) -> bool {
    const OPERATORS: &[&str] = &[
        "[]=", ">>>", "~/", "<<", ">>", "<=", ">=", "==", "[]", "+", "-", "*", "/", "%", "<", ">",
        "&", "^", "|", "~",
    ];
    for op in OPERATORS {
        if let Some(rest) = before_paren.strip_suffix(op)
            && ends_with_word(rest.trim_end(), "operator")
        {
            return true;
        }
    }
    false
}

fn is_non_callable_reserved_word(w: &str) -> bool {
    matches!(
        w,
        "assert"
            | "break"
            | "case"
            | "class"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "enum"
            | "extends"
            | "false"
            | "final"
            | "finally"
            | "in"
            | "is"
            | "new"
            | "null"
            | "rethrow"
            | "super"
            | "this"
            | "true"
            | "try"
            | "var"
            | "void"
            | "with"
    )
}

fn is_safe_anonymous_arrow_terminator(bytes: &[u8], after_close: usize) -> bool {
    let next = skip_ws_and_comments_bytes(bytes, after_close);
    matches!(
        bytes.get(next),
        None | Some(b')' | b',' | b';' | b']' | b'}' | b':')
    )
}

fn is_switch_brace(text: &str, brace_pos: usize) -> bool {
    let before = text[..brace_pos].trim_end();
    if !before.ends_with(')') && !before.ends_with('/') {
        return false;
    }
    let masked = mask_comments_and_strings(before);
    let trimmed = masked.trim_end();
    if !trimmed.ends_with(')') {
        return false;
    }
    let Some(open_paren) = matching_paren_backwards(trimmed.as_bytes(), trimmed.len() - 1) else {
        return false;
    };
    ends_with_word(trimmed[..open_paren].trim_end(), "switch")
}

fn is_switch_arm_head(text: &str, arrow_pos: usize) -> bool {
    let masked = mask_comments_and_strings(&text[..arrow_pos]);
    let mut prefix = masked.trim_end();
    if let Some(rest) = prefix.strip_suffix("async")
        && rest.bytes().last().is_none_or(|b| !is_ident_continue(b) && b != b'.')
    {
        prefix = rest.trim_end();
    }
    let Some(open_paren) = prefix
        .ends_with(')')
        .then(|| matching_paren_backwards(prefix.as_bytes(), prefix.len() - 1))
        .flatten()
    else {
        return false;
    };
    let mut head = prefix[..open_paren].trim_end();
    if head.ends_with('>') && !head.ends_with("=>") {
        let Some(open_angle) = matching_angle_backwards(head.as_bytes(), head.len() - 1) else {
            return false;
        };
        head = head[..open_angle].trim_end();
    }
    matches!(head.as_bytes().last(), Some(b'{' | b','))
}

fn classify_callable_body_prefix(text: &str, body_start: usize) -> Option<CallableBodyKind> {
    let masked = mask_comments_and_strings(&text[..body_start]);
    let mut prefix = masked.trim_end();
    if prefix
        .strip_suffix("async*")
        .or_else(|| prefix.strip_suffix("sync*"))
        .is_some_and(|rest| rest.bytes().last().is_none_or(|b| !is_ident_continue(b)))
    {
        return None;
    }
    if let Some(rest) = prefix.strip_suffix("async")
        && rest.bytes().last().is_none_or(|b| !is_ident_continue(b) && b != b'.')
        && !ends_with_word(rest.trim_end(), "get")
    {
        prefix = rest.trim_end();
    }
    if prefix.ends_with(')') {
        let open_paren = matching_paren_backwards(prefix.as_bytes(), prefix.len() - 1)?;
        let before_paren = prefix[..open_paren].trim_end();
        if is_operator_declaration_prefix(before_paren) {
            return Some(CallableBodyKind::Declaration);
        }
        let head = if before_paren.ends_with('>') && !before_paren.ends_with("=>") {
            let open_angle =
                matching_angle_backwards(before_paren.as_bytes(), before_paren.len() - 1)?;
            before_paren[..open_angle].trim_end()
        } else {
            before_paren
        };
        if head.is_empty() || head.ends_with("=>") {
            return Some(CallableBodyKind::Anonymous);
        }
        if let Some((before_ident, ident)) = trailing_ident(head) {
            if matches!(ident, "if" | "while" | "for" | "switch" | "catch" | "when") {
                return None;
            }
            if matches!(ident, "return" | "throw" | "else") {
                return Some(CallableBodyKind::Anonymous);
            }
            if ident == "yield" {
                let before_kw = before_ident.trim_end();
                if before_kw.is_empty() || before_kw.ends_with(['{', '}', ';', ':', ')']) {
                    return Some(CallableBodyKind::Anonymous);
                }
            }
            if is_non_callable_reserved_word(ident) {
                return None;
            }
            if let Some(before_dot) = before_ident.trim_end().strip_suffix('.')
                && trailing_ident(before_dot.trim_end())
                    .is_some_and(|(_, recv)| matches!(recv, "super" | "this"))
            {
                return None;
            }
            return Some(CallableBodyKind::Declaration);
        }
        return match head.as_bytes().last().copied() {
            Some(b'(' | b',' | b':' | b'=' | b'?' | b'[' | b'{') => {
                Some(CallableBodyKind::Anonymous)
            }
            Some(b')') => {
                let head_open = matching_paren_backwards(head.as_bytes(), head.len() - 1)?;
                let (_, kw) = trailing_ident(head[..head_open].trim_end())?;
                if matches!(kw, "if" | "for") {
                    Some(CallableBodyKind::Anonymous)
                } else {
                    None
                }
            }
            _ => None,
        };
    }

    // Check getter: `... get foo`
    let (before_ident, ident) = trailing_ident(prefix)?;
    if matches!(
        ident,
        "if" | "while" | "for" | "switch" | "catch" | "when" | "return" | "throw" | "else" | "yield"
    ) || is_non_callable_reserved_word(ident)
    {
        return None;
    }
    if ends_with_word(before_ident.trim_end(), "get") {
        Some(CallableBodyKind::Declaration)
    } else {
        None
    }
}

fn find_anonymous_arrow_body_end(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    let mut dp = 0usize;
    let mut db = 0usize;
    let mut dk = 0usize;
    let mut ternary_depth = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        match b {
            b'(' => dp += 1,
            b')' => {
                if dp == 0 && db == 0 && dk == 0 {
                    return Some(i);
                }
                if dp == 0 {
                    return None;
                }
                dp -= 1;
            }
            b'{' => db += 1,
            b'}' => {
                if dp == 0 && db == 0 && dk == 0 {
                    return Some(i);
                }
                if db == 0 {
                    return None;
                }
                db -= 1;
            }
            b'[' => dk += 1,
            b']' => {
                if dp == 0 && db == 0 && dk == 0 {
                    return Some(i);
                }
                if dk == 0 {
                    return None;
                }
                dk -= 1;
            }
            b'?' if dp == 0 && db == 0 && dk == 0 => {
                if bytes.get(i + 1) == Some(&b'?') {
                    i += 2;
                    continue;
                }
                if !matches!(bytes.get(i + 1), Some(b'.' | b'[')) {
                    let next = skip_ws_and_comments_bytes(bytes, i + 1);
                    if !matches!(
                        bytes.get(next),
                        None | Some(b')' | b',' | b';' | b']' | b'}' | b':')
                    ) {
                        ternary_depth += 1;
                    }
                }
            }
            b':' if dp == 0 && db == 0 && dk == 0 => {
                if ternary_depth > 0 {
                    ternary_depth -= 1;
                } else {
                    return Some(i);
                }
            }
            b',' | b';' if dp == 0 && db == 0 && dk == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    if dp == 0 && db == 0 && dk == 0 {
        Some(len)
    } else {
        None
    }
}

fn matching_paren_backwards(bytes: &[u8], close: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = close;
    loop {
        if bytes[i] == b')' {
            depth += 1;
        } else if bytes[i] == b'(' {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        if i == 0 {
            return None;
        }
        i -= 1;
    }
}

fn find_arrow_body_semicolon(bytes: &[u8], mut i: usize) -> Option<usize> {
    let len = bytes.len();
    let mut dp = 0usize;
    let mut db = 0usize;
    let mut dk = 0usize;
    while i < len {
        let b = bytes[i];
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        match b {
            b'(' => dp += 1,
            b')' => {
                if dp == 0 {
                    return None;
                }
                dp -= 1;
            }
            b'{' => db += 1,
            b'}' => {
                if db == 0 {
                    return None;
                }
                db -= 1;
            }
            b'[' => dk += 1,
            b']' => {
                if dk == 0 {
                    return None;
                }
                dk -= 1;
            }
            b',' if dp == 0 && db == 0 && dk == 0 => return None,
            b';' if dp == 0 && db == 0 && dk == 0 => return Some(i),
            _ => {}
        }
        i += 1;
    }
    None
}

fn has_top_level_semicolon(trimmed_stmt: &str) -> bool {
    let bytes = trimmed_stmt.as_bytes();
    let mut i = 0usize;
    let mut dp = 0usize;
    let mut db = 0usize;
    let mut dk = 0usize;
    let mut count = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        match b {
            b'(' => dp += 1,
            b')' => dp = dp.saturating_sub(1),
            b'{' => db += 1,
            b'}' => db = db.saturating_sub(1),
            b'[' => dk += 1,
            b']' => dk = dk.saturating_sub(1),
            b';' if dp == 0 && db == 0 && dk == 0 => {
                count += 1;
                if count > 1 {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn is_import_keyword_at(bytes: &[u8], i: usize) -> bool {
    bytes.get(i..i + 6) == Some(b"import")
        && bytes
            .get(i + 6)
            .is_some_and(|b| b.is_ascii_whitespace() || *b == b'\'' || *b == b'"')
}

fn skip_ws_and_comments_bytes(bytes: &[u8], mut i: usize) -> usize {
    let len = bytes.len();
    while i < len {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
        } else {
            break;
        }
    }
    i
}

fn skip_block_comment(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 2;
    let mut depth = 1usize;
    while i < bytes.len() && depth > 0 {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
        } else {
            i += 1;
        }
    }
    i
}

fn find_directive_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw);
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i = skip_block_comment(bytes, i);
            continue;
        }
        if b == b';' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn contains_comment(bytes: &[u8], start: usize, end: usize) -> bool {
    let mut i = start;
    while i < end {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let raw = i > 0 && bytes[i - 1] == b'r';
            i = scan_string(bytes, i, b, raw).min(end);
            continue;
        }
        if b == b'/' && (bytes.get(i + 1) == Some(&b'/') || bytes.get(i + 1) == Some(&b'*')) {
            return true;
        }
        i += 1;
    }
    false
}

fn extract_first_quoted(stmt: &str) -> Option<String> {
    let bytes = stmt.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b == b'\'' || b == b'"' {
            let end = scan_string(bytes, idx, b, idx > 0 && bytes[idx - 1] == b'r');
            if end > idx + 1 && bytes[end - 1] == b {
                return Some(stmt[idx + 1..end - 1].to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_dart_keywords_doc_refs_and_flutter_widgets() {
        let src = "\
/// Renders [MyApp].
@immutable
class MyApp extends StatelessWidget {
  final Color color = Colors.blue;
  Widget build(BuildContext context) => Text('hi');
}
";
        let tokens = dart_semantic_tokens(src, HighlightProfile::FLUTTER);
        assert!(tokens.iter().any(|t| t.kind == SemanticKind::Decorator));
        assert!(tokens.iter().any(|t| t.kind == SemanticKind::Type && t.modifiers.contains(&SemanticMod::Documentation)));
        assert!(tokens.iter().any(|t| t.kind == SemanticKind::Class && t.modifiers.contains(&SemanticMod::DefaultLibrary)));
        assert!(tokens.iter().any(|t| t.kind == SemanticKind::EnumMember));
        assert!(tokens.iter().any(|t| t.kind == SemanticKind::String));
        // Tokens must be non-overlapping and sorted.
        for pair in tokens.windows(2) {
            assert!(pair[0].span.end <= pair[1].span.start, "overlapping tokens: {pair:?}");
        }
    }

    #[test]
    fn finds_runnables_directives_and_folds() {
        let src = "\
import 'dart:async';
import 'src/helper.dart';

/// Doc line 1
/// Doc line 2
void main() {
  testWidgets('renders title', (tester) async {});
}
";
        let runnables = find_runnables(src);
        assert_eq!(runnables.len(), 2);
        assert_eq!(runnables[0].kind, RunnableKind::Main);
        assert_eq!(runnables[1].kind, RunnableKind::TestWidget);
        assert_eq!(runnables[1].test_name.as_deref(), Some("renders title"));

        let directives = find_directives(src);
        assert_eq!(directives.len(), 2);
        assert_eq!(directives[1].uri, "src/helper.dart");

        let folds = find_fold_ranges(src);
        assert!(folds.iter().any(|f| f.kind == DartFoldKind::Imports && f.start_line == 0 && f.end_line == 1));
        assert!(folds.iter().any(|f| f.kind == DartFoldKind::Comment && f.start_line == 3 && f.end_line == 4));
    }

    #[test]
    fn dart_overlay_highlights_generic_and_static_calls_without_clobbering() {
        let src = "\
/// Reads a [AppSourceAGIChat] from its plain JSON.
@Freezed(makeCollectionsUnmodifiable: false)
AppSourceAGIChat appSourceAGIChatFromMap(Map<String, dynamic> json) {
  if (a < b && c > (d)) {
    for (var x in items) { return (x); }
  }
  final m = {'key': 1, mapKey: 2};
  return AppSourceAGIChat(
    enabled: readBool(data: json['enabled'], defVal: true),
    allowedAccesses: readList<String>(data: json['allowedAccesses']),
    onboarding: readMap<String, AppSourceAGIChatSuggestion>(data: json['onboarding']),
    conv: (dynamic v, int i) => IcaModelOption.fromJson(json: v),
    loaded: obj.load<int>(1),
  );
}
";
        let tokens = dart_overlay_semantic_tokens(src, true);
        let text_of = |t: &DartToken| -> &str {
            let line = src.lines().nth(t.span.start.line as usize).unwrap();
            &line[t.span.start.character as usize..t.span.end.character as usize]
        };
        let names: Vec<_> = tokens.iter().map(|t| (text_of(t), t.kind, t.modifiers.clone())).collect();

        assert!(names.contains(&("@Freezed", SemanticKind::Decorator, Vec::new())));
        assert!(names.contains(&("makeCollectionsUnmodifiable", SemanticKind::Parameter, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("enabled", SemanticKind::Parameter, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("data", SemanticKind::Parameter, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("AppSourceAGIChat", SemanticKind::Type, vec![SemanticMod::Documentation])));
        assert!(names.contains(&("Map", SemanticKind::Type, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("String", SemanticKind::Type, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("dynamic", SemanticKind::Type, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("int", SemanticKind::Type, vec![SemanticMod::DefaultLibrary])));
        assert!(names.contains(&("appSourceAGIChatFromMap", SemanticKind::Function, vec![SemanticMod::Declaration])));
        assert!(names.contains(&("readBool", SemanticKind::Function, vec![SemanticMod::Declaration])));
        assert!(names.contains(&("readList", SemanticKind::Function, vec![SemanticMod::Declaration])));
        assert!(names.contains(&("readMap", SemanticKind::Function, vec![SemanticMod::Declaration])));
        assert!(names.contains(&(
            "fromJson",
            SemanticKind::Method,
            vec![SemanticMod::Declaration, SemanticMod::Static]
        )));
        assert!(names.contains(&("load", SemanticKind::Method, vec![SemanticMod::Declaration])));

        assert!(names.contains(&("json", SemanticKind::Parameter, vec![SemanticMod::DefaultLibrary])));

        // Ensure keywords, map keys, non-core types, constructors, and comparison `a < b && c > (d)` are NOT emitted.
        for forbidden in ["if", "for", "return", "a", "b", "c", "AppSourceAGIChat", "json", "mapKey"] {
            if forbidden == "AppSourceAGIChat" {
                assert!(!names.iter().any(|(n, k, m)| *n == forbidden && (*k != SemanticKind::Type || !m.contains(&SemanticMod::Documentation))));
            } else if forbidden == "json" {
                assert!(!names.iter().any(|(n, k, _)| *n == forbidden && *k != SemanticKind::Parameter));
            } else {
                assert!(!names.iter().any(|(n, _, _)| *n == forbidden), "unexpected token for {forbidden}");
            }
        }
        for pair in tokens.windows(2) {
            assert!(pair[0].span.end <= pair[1].span.start, "overlapping tokens: {pair:?}");
        }
    }

    #[test]
    fn flutter_overlay_emits_only_widgets_colors_and_icons() {
        let src = "Widget build(BuildContext context) => Icon(Icons.favorite, color: Colors.blue);";
        let tokens = flutter_overlay_semantic_tokens(src);
        let words: Vec<_> = tokens
            .iter()
            .map(|t| (&src[t.span.start.character as usize..t.span.end.character as usize], t.kind))
            .collect();
        assert!(words.contains(&("Widget", SemanticKind::Class)));
        assert!(words.contains(&("BuildContext", SemanticKind::Class)));
        assert!(words.contains(&("Icon", SemanticKind::Class)));
        assert!(words.contains(&("favorite", SemanticKind::EnumMember)));
        assert!(words.contains(&("blue", SemanticKind::EnumMember)));
        assert!(!words.iter().any(|(w, _)| *w == "build"));
    }

    #[test]
    fn sorts_and_dedups_dart_imports_safely() {
        let src = "\
library my_lib;

import 'zeta.dart';
import 'package:z/z.dart';
import 'dart:math';
import 'package:a/a.dart'
    show Foo, Bar;
import 'dart:async';
import 'dart:async';

void main() {}
";
        let (span, replacement) = sort_dart_imports(src).expect("should sort imports");
        assert_eq!(span.start.line, 2);
        assert_eq!(
            replacement,
            "\
import 'dart:async';
import 'dart:math';

import 'package:a/a.dart'
    show Foo, Bar;
import 'package:z/z.dart';

import 'zeta.dart';"
        );

        let already_sorted = "\
import 'dart:async';

import 'package:a/a.dart';

import 'local.dart';
";
        assert!(sort_dart_imports(already_sorted).is_none());

        let with_comment = "\
import 'b.dart';
// keep this comment
import 'a.dart';
";
        assert!(sort_dart_imports(with_comment).is_none());
    }

    fn apply_span_edit(src: &str, span: TextSpan, replacement: &str) -> String {
        let idx = LineIndex::new(src);
        let start = idx.offset_at(src, span.start);
        let end = idx.offset_at(src, span.end);
        format!("{}{}{}", &src[..start], replacement, &src[end..])
    }

    #[test]
    fn toggles_expression_and_block_bodies() {
        let block_src = "\
int add(int a, int b) {
  return a + b;
}

Future<String> load() async {
  return 'ok';
}

Iterable<int> gen() sync* {
  return;
}
";
        let (title, _, rep) = toggle_expression_body(block_src, 1).unwrap();
        assert_eq!(title, "Convert to expression body");
        assert_eq!(rep, "=> a + b;");

        let (_, _, async_rep) = toggle_expression_body(block_src, 4).unwrap();
        assert_eq!(async_rep, "=> 'ok';");

        assert!(toggle_expression_body(block_src, 8).is_none());

        let arrow_src = "\
class Foo {
  int get value => 42;
  int square(int x) => x * x;
}
";
        let (title, _, rep) = toggle_expression_body(arrow_src, 1).unwrap();
        assert_eq!(title, "Convert to block body");
        assert_eq!(rep, "{\n    return 42;\n  }");

        let (_, _, sq_rep) = toggle_expression_body(arrow_src, 2).unwrap();
        assert_eq!(sq_rep, "{\n    return x * x;\n  }");
    }

    #[test]
    fn preserves_anonymous_functions_and_distinguishes_declarations() {
        // Exact callback-in-argument repro from PR #435 review
        let callback_src = "\
List<int> twice(List<int> xs) {
  return xs.map((n) {
    return n * 2;
  }).toList();
}
";
        let (title, span, rep) = toggle_expression_body(callback_src, 2).unwrap();
        assert_eq!(title, "Convert to expression body");
        assert_eq!(rep, "=> n * 2");
        assert_eq!(
            apply_span_edit(callback_src, span, &rep),
            "\
List<int> twice(List<int> xs) {
  return xs.map((n) => n * 2).toList();
}
"
        );

        // Declaration controls emit semicolon
        let decls_src = "\
class Foo {
  int get value {
    return 42;
  }

  Future<int> get asyncVal async {
    return 7;
  }

  T id<T>(T x) {
    return x;
  }

  Foo operator +(Foo other) {
    return other;
  }

  factory Foo.create() {
    return Foo._();
  }

  void outer() {
    int local(int x) {
      return x + 1;
    }
  }
}
";
        for line in [2, 6, 10, 14, 18, 23] {
            let (title, _, rep) = toggle_expression_body(decls_src, line).unwrap();
            assert_eq!(title, "Convert to expression body", "line {line}");
            assert!(rep.ends_with(';'), "expected semicolon on line {line}: {rep}");
        }

        // Named argument callback
        let named_arg = "\
Widget build() {
  return ListView.builder(
    itemBuilder: (context, i) {
      return Text('$i');
    },
  );
}
";
        let (_, span, rep) = toggle_expression_body(named_arg, 3).unwrap();
        assert_eq!(rep, "=> Text('$i')");
        assert_eq!(
            apply_span_edit(named_arg, span, &rep),
            "\
Widget build() {
  return ListView.builder(
    itemBuilder: (context, i) => Text('$i'),
  );
}
"
        );

        // Async callback & comments before parameter list
        let commented_cb = "\
Future<void> run(List<int> xs) async {
  await Future.wait(xs.map(
    // mapper
    (n) /* async */ async {
      return n + 1;
    },
  ));
}
";
        let (_, span, rep) = toggle_expression_body(commented_cb, 4).unwrap();
        assert_eq!(rep, "=> n + 1");
        assert_eq!(
            apply_span_edit(commented_cb, span, &rep),
            "\
Future<void> run(List<int> xs) async {
  await Future.wait(xs.map(
    // mapper
    (n) /* async */ async => n + 1,
  ));
}
"
        );

        // Variable-assigned, generic, returned, arrow-returned, and collection-if closures
        let closures = [
            (
                "final fn = (int x) {\n  return x * 2;\n};\n",
                1,
                "final fn = (int x) => x * 2;\n",
            ),
            (
                "final id = <T>(T x) {\n  return x;\n};\n",
                1,
                "final id = <T>(T x) => x;\n",
            ),
            (
                "Function make(int a) {\n  return (int b) {\n    return a + b;\n  };\n}\n",
                2,
                "Function make(int a) {\n  return (int b) => a + b;\n}\n",
            ),
            (
                "Function make(int a) => (int b) {\n  return a + b;\n};\n",
                1,
                "Function make(int a) => (int b) => a + b;\n",
            ),
            (
                "final fns = [if (cond) (int x) {\n  return x;\n}];\n",
                1,
                "final fns = [if (cond) (int x) => x];\n",
            ),
        ];
        for (src, line, expected) in closures {
            let (title, span, rep) = toggle_expression_body(src, line).unwrap();
            assert_eq!(title, "Convert to expression body");
            assert_eq!(apply_span_edit(src, span, &rep), expected);
        }

        // Unsafe / non-callable cases are declined
        let declined = [
            ("final x = () {\n  return 42;\n}();\n", 1),
            ("final s = () {\n  return 42;\n}.toString();\n", 1),
            ("int f(bool c) {\n  if (c) {\n    return 1;\n  }\n  return 0;\n}\n", 2),
            ("int f(List<int> xs) {\n  for (final x in xs) {\n    return x;\n  }\n  return 0;\n}\n", 2),
            ("Stream<int> s() async* {\n  return;\n}\n", 1),
        ];
        for (src, line) in declined {
            assert!(
                toggle_expression_body(src, line).is_none(),
                "expected None for:\n{src}"
            );
        }

        // arrow_to_block preserves outer delimiters for anonymous functions and declines switch arms
        let arrow_cb = "List<int> twice(List<int> xs) {\n  return xs.map((n) => n * 2).toList();\n}\n";
        let (title, span, rep) = toggle_expression_body(arrow_cb, 1).unwrap();
        assert_eq!(title, "Convert to block body");
        assert_eq!(
            apply_span_edit(arrow_cb, span, &rep),
            "List<int> twice(List<int> xs) {\n  return xs.map((n) {\n    return n * 2;\n  }).toList();\n}\n"
        );

        let arrow_var = "final fn = (int x) => x * 2;\n";
        let (title, span, rep) = toggle_expression_body(arrow_var, 0).unwrap();
        assert_eq!(title, "Convert to block body");
        assert_eq!(
            apply_span_edit(arrow_var, span, &rep),
            "final fn = (int x) {\n  return x * 2;\n};\n"
        );

        let switch_expr = "\
final res = switch (pair) {
  (int a, int b) => a + b,
  _ => 0,
};
";
        assert!(toggle_expression_body(switch_expr, 1).is_none());
    }
}
