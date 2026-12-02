use dart_core::dart_syntax::{DartToken, SemanticKind, SemanticMod};
use openidea_plugin::host;
use openidea_plugin::semantic_tokens::{Document, SemanticToken, SemanticTokens, TokenKind, TokenModifier};
use openidea_plugin::{Position, Range};

fn to_semantic_tokens(raw: &[DartToken]) -> Vec<SemanticToken> {
    raw.iter()
        .map(|tok| {
            let mut st = SemanticToken::new(
                Range::new(
                    Position::new(tok.span.start.line, tok.span.start.character),
                    Position::new(tok.span.end.line, tok.span.end.character),
                ),
                map_kind(tok.kind),
            );
            for m in &tok.modifiers {
                st = st.modifier(map_modifier(*m));
            }
            st
        })
        .collect()
}

pub(crate) fn setting_bool(key: &str, default: bool) -> bool {
    host::setting(key)
        .and_then(|raw| serde_json::from_str::<bool>(&raw).ok())
        .unwrap_or(default)
}

fn map_kind(kind: SemanticKind) -> TokenKind {
    match kind {
        SemanticKind::Namespace => TokenKind::Namespace,
        SemanticKind::Type => TokenKind::Type,
        SemanticKind::Class => TokenKind::Class,
        SemanticKind::Enum => TokenKind::Enum,
        SemanticKind::Interface => TokenKind::Interface,
        SemanticKind::Struct => TokenKind::Struct,
        SemanticKind::TypeParameter => TokenKind::TypeParameter,
        SemanticKind::Parameter => TokenKind::Parameter,
        SemanticKind::Variable => TokenKind::Variable,
        SemanticKind::Property => TokenKind::Property,
        SemanticKind::EnumMember => TokenKind::EnumMember,
        SemanticKind::Event => TokenKind::Event,
        SemanticKind::Function => TokenKind::Function,
        SemanticKind::Method => TokenKind::Method,
        SemanticKind::Macro => TokenKind::Macro,
        SemanticKind::Keyword => TokenKind::Keyword,
        SemanticKind::Modifier => TokenKind::Modifier,
        SemanticKind::Comment => TokenKind::Comment,
        SemanticKind::String => TokenKind::String,
        SemanticKind::Number => TokenKind::Number,
        SemanticKind::Regexp => TokenKind::Regexp,
        SemanticKind::Operator => TokenKind::Operator,
        SemanticKind::Decorator => TokenKind::Decorator,
    }
}

fn map_modifier(m: SemanticMod) -> TokenModifier {
    match m {
        SemanticMod::Declaration => TokenModifier::Declaration,
        SemanticMod::Definition => TokenModifier::Definition,
        SemanticMod::Readonly => TokenModifier::Readonly,
        SemanticMod::Static => TokenModifier::Static,
        SemanticMod::Deprecated => TokenModifier::Deprecated,
        SemanticMod::Abstract => TokenModifier::Abstract,
        SemanticMod::Async => TokenModifier::Async,
        SemanticMod::Documentation => TokenModifier::Documentation,
        SemanticMod::DefaultLibrary => TokenModifier::DefaultLibrary,
    }
}

impl SemanticTokens for crate::DartPlugin {
    fn semantic_tokens(&mut self, doc: &Document) -> Vec<SemanticToken> {
        if !setting_bool("semanticHighlighting", true) {
            return Vec::new();
        }
        if doc.path.ends_with("pubspec.yaml") || doc.path.ends_with("analysis_options.yaml") {
            let raw = self.cached_pubspec_tokens(&doc.path, doc.version, &doc.text);
            to_semantic_tokens(raw)
        } else if doc.language == "dart" || doc.path.ends_with(".dart") {
            let highlight_calls = setting_bool("highlightFunctionCalls", true);
            let raw = self.cached_dart_tokens(&doc.path, doc.version, &doc.text, highlight_calls);
            to_semantic_tokens(raw)
        } else {
            Vec::new()
        }
    }
}
