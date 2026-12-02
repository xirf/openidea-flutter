use crate::highlighting::{setting_bool, setting_u32};
use dart_core::TextPos;
use dart_core::dart_syntax::RunnableKind;
use dart_core::flutter_catalog::{
    CUPERTINO_COLORS, FLUTTER_ICONS, MATERIAL_COLORS, format_color_presentations,
};
use dart_core::flutter_widgets::{
    ExtractError, MoveDirection, WrapKind, can_extract_flutter_widget,
    can_move_widget_in_children, convert_stateful_to_stateless, convert_stateless_to_stateful,
    extract_flutter_widget, move_widget_in_children, remove_widget_wrapper, swap_row_column,
    wrap_with_custom_widget, wrap_with_widget,
};
use dart_core::pubspec::Pubspec;
use openidea_plugin::diagnostics::DiagnosticsProvider;
use openidea_plugin::file_actions::{FileAction, FileActions, FileOperation};
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::inlay_hints::{InlayHint, InlayHints, InlayKind};
use openidea_plugin::language_features::{
    CodeLens, ColorInfo, Document as LfDoc, DocumentLink, GutterAction, LanguageFeatures,
};
use openidea_plugin::providers::{
    CodeAction, CompletionItem, CompletionKind, Document, LineMarker, Providers,
};
use openidea_plugin::{Diagnostic, Error, Location, Position, Range, Severity, TextEdit, host};

fn is_dart(path: &str, lang: &str) -> bool {
    lang == "dart" || path.ends_with(".dart")
}

fn is_pubspec(path: &str) -> bool {
    path.ends_with("/pubspec.yaml") || path == "pubspec.yaml" || path.ends_with("\\pubspec.yaml")
}

fn to_range(span: dart_core::TextSpan) -> Range {
    Range::new(
        Position::new(span.start.line, span.start.character),
        Position::new(span.end.line, span.end.character),
    )
}

fn pos_in_span(at: Position, span: dart_core::TextSpan) -> bool {
    at.line == span.start.line
        && at.character >= span.start.character
        && at.character <= span.end.character
}

impl InlayHints for crate::FlutterPlugin {
    fn inlay_hints(&mut self, doc: &openidea_plugin::inlay_hints::Document, range: Range) -> Vec<InlayHint> {
        if !setting_bool("closingLabels", false) || !is_dart(&doc.path, &doc.language) {
            return Vec::new();
        }
        let min_lines = setting_u32("closingLabelsMinLines", 2);
        self.cached_closing_labels(&doc.path, doc.version, &doc.text, min_lines)
            .into_iter()
            .filter(|l| l.pos.line >= range.start.line && l.pos.line <= range.end.line)
            .map(|l| {
                InlayHint::new(Position::new(l.pos.line, l.pos.character), l.label)
                    .kind(InlayKind::Other)
                    .tooltip(l.tooltip)
                    .padding_left()
            })
            .collect()
    }
}

impl LanguageFeatures for crate::FlutterPlugin {
    fn colors(&mut self, doc: &LfDoc) -> Vec<ColorInfo> {
        if !setting_bool("colorPreviews", true) || !is_dart(&doc.path, &doc.language) {
            return Vec::new();
        }
        self.cached_colors(&doc.path, doc.version, &doc.text)
            .iter()
            .map(|c| {
                let (r, g, b, a) = c.rgba_f32();
                ColorInfo {
                    range: to_range(c.span),
                    red: r,
                    green: g,
                    blue: b,
                    alpha: a,
                }
            })
            .collect()
    }

    fn color_presentations(&mut self, _doc: &LfDoc, color: ColorInfo) -> Vec<String> {
        format_color_presentations(color.red, color.green, color.blue, color.alpha)
    }

    fn gutter_actions(&mut self, doc: &LfDoc) -> Vec<GutterAction> {
        if !is_dart(&doc.path, &doc.language) {
            return Vec::new();
        }
        let is_flutter = self
            .cached_pubspec(&doc.path)
            .is_some_and(|spec| spec.is_flutter_project());
        let mut actions = Vec::new();
        for r in self.cached_runnables(&doc.path, doc.version, &doc.text) {
            if r.kind == RunnableKind::TestWidget
                || (is_flutter && matches!(r.kind, RunnableKind::Test | RunnableKind::Group))
            {
                let arg = r
                    .test_name
                    .as_deref()
                    .map(|n| format!("name:{n}"))
                    .unwrap_or_else(|| doc.path.clone());
                actions.push(GutterAction {
                    line: r.line,
                    icon: Some("run".into()),
                    tooltip: r.label.clone(),
                    command: "run-widget-test".into(),
                    argument: Some(arg),
                });
            }
        }
        actions
    }

    fn code_lenses(&mut self, doc: &LfDoc) -> Vec<CodeLens> {
        if is_pubspec(&doc.path) {
            let spec = self.cached_doc_pubspec(&doc.path, doc.version, &doc.text);
            if !spec.is_flutter_project() {
                return Vec::new();
            }
            let line = spec.flutter_section_line.unwrap_or(0);
            let range = Range::new(Position::new(line, 0), Position::new(line, 0));
            return vec![
                CodeLens {
                    range,
                    title: "Flutter pub get".into(),
                    command: "pub-get".into(),
                    argument: None,
                },
                CodeLens {
                    range,
                    title: "Flutter clean".into(),
                    command: "clean".into(),
                    argument: None,
                },
                CodeLens {
                    range,
                    title: "Flutter doctor".into(),
                    command: "doctor".into(),
                    argument: None,
                },
            ];
        }
        if is_dart(&doc.path, &doc.language) {
            let is_flutter = self
                .cached_pubspec(&doc.path)
                .is_some_and(|spec| spec.is_flutter_project());
            return self
                .cached_runnables(&doc.path, doc.version, &doc.text)
                .iter()
                .filter_map(|r| {
                    let title = match r.kind {
                        RunnableKind::TestWidget => "Run widget test",
                        RunnableKind::Test if is_flutter => "Run Flutter test",
                        RunnableKind::Group if is_flutter => "Run test group",
                        _ => return None,
                    };
                    Some(CodeLens {
                        range: Range::new(Position::new(r.line, 0), Position::new(r.line, 0)),
                        title: title.into(),
                        command: "run-widget-test".into(),
                        argument: Some(
                            r.test_name
                                .as_deref()
                                .map(|n| format!("name:{n}"))
                                .unwrap_or_else(|| doc.path.clone()),
                        ),
                    })
                })
                .collect();
        }
        Vec::new()
    }

    fn document_links(&mut self, doc: &LfDoc) -> Vec<DocumentLink> {
        if !is_pubspec(&doc.path) {
            return Vec::new();
        }
        let Some(project) = host::project_of(&doc.path) else {
            return Vec::new();
        };
        let Ok(root_owned) = project.root() else {
            return Vec::new();
        };
        let root = root_owned.trim_end_matches('/');
        let spec = self.cached_doc_pubspec(&doc.path, doc.version, &doc.text);
        spec.assets
            .iter()
            .filter_map(|a| {
                let rel = a.value.trim_start_matches('/');
                if project.exists(rel).unwrap_or(false) {
                    Some(DocumentLink {
                        range: to_range(a.span),
                        target: format!("{root}/{rel}"),
                    })
                } else {
                    None
                }
            })
            .collect()
    }
}

impl HoverProvider for crate::FlutterPlugin {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        if !is_dart(&doc.path, &doc.language) {
            return None;
        }
        if setting_bool("colorPreviews", true) {
            for c in self.cached_colors(&doc.path, doc.version, &doc.text) {
                if pos_in_span(at, c.span) {
                    let (r, g, b, a) = c.rgba_f32();
                    let md = format!(
                        "**Flutter Color** `{}`\n\n- ARGB: `0x{:08X}`\n- RGB: `({}, {}, {})` · Alpha: `{:.0}%`",
                        c.label,
                        c.argb,
                        (r * 255.0).round() as u8,
                        (g * 255.0).round() as u8,
                        (b * 255.0).round() as u8,
                        a * 100.0
                    );
                    return Some(Hover::new(md).range(to_range(c.span)));
                }
            }
        }
        if setting_bool("iconPreviews", true) {
            for icon in self.cached_icons(&doc.path, doc.version, &doc.text) {
                if pos_in_span(at, icon.span) {
                    let md = match icon.entry {
                        Some(e) => format!(
                            "**{} Icon** `{}`\n\n- Codepoint: `U+{:04X}`\n- Category: {}",
                            e.family, icon.full_name, e.codepoint, e.category
                        ),
                        None => format!("**Flutter Icon** `{}`", icon.full_name),
                    };
                    return Some(Hover::new(md).range(to_range(icon.span)));
                }
            }
        }
        None
    }
}

impl Providers for crate::FlutterPlugin {
    fn completion(&mut self, doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
        if is_pubspec(&doc.path) {
            let line = doc.text.lines().nth(at.line as usize).unwrap_or("");
            if line.trim_start().starts_with('-')
                && let Some(project) = host::project_of(&doc.path)
                && let Ok(files) = project.find_files("assets/**", 40)
            {
                return files
                    .into_iter()
                    .map(|f| {
                        let mut item = CompletionItem::new(&f, CompletionKind::File);
                        item.detail = Some("Flutter asset".into());
                        item
                    })
                    .collect();
            }
            return [
                ("flutter", "flutter:\n  uses-material-design: true\n  assets:\n    - $0"),
                ("uses-material-design", "uses-material-design: true$0"),
                ("assets", "assets:\n    - assets/$0"),
                ("fonts", "fonts:\n    - family: ${1:FontName}\n      fonts:\n        - asset: assets/fonts/${2:font}.ttf$0"),
            ]
            .into_iter()
            .map(|(label, snip)| {
                let mut item = CompletionItem::new(label, CompletionKind::Property);
                item.insert_text = snip.into();
                item.snippet = true;
                item.detail = Some("Flutter pubspec key".into());
                item
            })
            .collect();
        }

        if !is_dart(&doc.path, &doc.language) {
            return Vec::new();
        }
        let line = doc.text.lines().nth(at.line as usize).unwrap_or("");
        let byte_col = dart_core::utf16_col_to_byte(line, at.character);
        let before = &line[..byte_col.min(line.len())];

        if before.ends_with("Colors.") {
            return MATERIAL_COLORS
                .iter()
                .map(|(name, argb)| {
                    let mut item = CompletionItem::new(name, CompletionKind::Color);
                    item.detail = Some(format!("#{argb:08X}"));
                    item
                })
                .collect();
        }
        if before.ends_with("CupertinoColors.") {
            return CUPERTINO_COLORS
                .iter()
                .map(|(name, argb)| {
                    let mut item = CompletionItem::new(name, CompletionKind::Color);
                    item.detail = Some(format!("#{argb:08X}"));
                    item
                })
                .collect();
        }
        if before.ends_with("Icons.") && setting_bool("iconPreviews", true) {
            return FLUTTER_ICONS
                .iter()
                .filter(|e| e.family == "Material")
                .map(|e| {
                    let mut item = CompletionItem::new(e.name, CompletionKind::EnumMember);
                    item.detail = Some(format!("Material Icon · U+{:04X}", e.codepoint));
                    item
                })
                .collect();
        }
        if before.ends_with("CupertinoIcons.") && setting_bool("iconPreviews", true) {
            return FLUTTER_ICONS
                .iter()
                .filter(|e| e.family == "Cupertino")
                .map(|e| {
                    let mut item = CompletionItem::new(e.name, CompletionKind::EnumMember);
                    item.detail = Some(format!("Cupertino Icon · U+{:04X}", e.codepoint));
                    item
                })
                .collect();
        }
        if let Some((quote_idx, typed_prefix)) = inside_string_prefix(before)
            && let Some(spec) = self.cached_pubspec(&doc.path)
            && spec.is_flutter_project()
            && !spec.assets.is_empty()
        {
            let before_quote = &before[..quote_idx];
            let is_asset_call = [
                "Image.asset(",
                "AssetImage(",
                "ExactAssetImage(",
                "rootBundle.load",
                "SvgPicture.asset(",
                "Lottie.asset(",
                "RiveAnimation.asset(",
            ]
            .iter()
            .any(|k| before_quote.contains(k));
            let matches_declared_dir = spec.assets.iter().any(|a| {
                if a.is_font {
                    return false;
                }
                let decl = a.value.trim_start_matches('/');
                typed_prefix.starts_with(decl)
                    || (!typed_prefix.is_empty() && decl.starts_with(typed_prefix))
            });
            if is_asset_call || matches_declared_dir {
                return self
                    .cached_declared_assets(&doc.path)
                    .into_iter()
                    .filter(|asset| asset.starts_with(typed_prefix))
                    .map(|asset| {
                        let mut item = CompletionItem::new(&asset, CompletionKind::File);
                        item.detail = Some("Flutter asset".into());
                        item
                    })
                    .collect();
            }
        }
        if let Some((_, prefix)) = ident_prefix_before_cursor(before) {
            let symbols = self.cached_flutter_gen_symbols(&doc.path);
            if symbols.is_empty() {
                return Vec::new();
            }
            let prefix_lower = prefix.to_ascii_lowercase();
            let imports = self.cached_imports(&doc.path, doc.version, &doc.text);
            let insert_pos = import_insert_position(imports);
            let mut items = Vec::new();
            for sym in symbols {
                if sym.name.to_ascii_lowercase().starts_with(&prefix_lower)
                    && !already_imports_flutter_gen(imports, &sym.import_uri, &sym.file_name)
                {
                    let mut item = CompletionItem::new(&sym.name, CompletionKind::Class);
                    item.detail = Some(format!("flutter_gen · {}", sym.import_uri));
                    item.sort_text = Some(format!("0000_{}", sym.name));
                    item.documentation = Some(sym.doc);
                    item.additional_edits = vec![TextEdit {
                        range: Range::new(insert_pos, insert_pos),
                        text: format!("import '{}';\n", sym.import_uri),
                    }];
                    items.push(item);
                }
            }
            if !items.is_empty() {
                return items;
            }
        }
        Vec::new()
    }

    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        if !setting_bool("widgetCodeActions", true) || !is_dart(&doc.path, &doc.language) {
            return Vec::new();
        }
        let mut actions = Vec::new();
        let pos = TextPos::new(selection.start.line, selection.start.character);

        if let Some(span) = self.cached_widget_at_cursor(&doc.path, doc.version, &doc.text, pos) {
            if can_extract_flutter_widget(&doc.text, &span).is_ok() {
                // Deferred Extract Widget (uses host::input in resolve_code_action)
                actions.push(CodeAction {
                    title: format!("Extract Flutter Widget ({})...", span.name),
                    kind: Some("refactor".into()),
                    preferred: false,
                    edits: Vec::new(),
                    data: Some(format!("extract:{}:{}", selection.start.line, selection.start.character)),
                });
            }

            if let Some((swap_title, swap_span, swap_text)) = swap_row_column(&doc.text, &span) {
                actions.push(CodeAction {
                    title: swap_title.into(),
                    kind: Some("refactor".into()),
                    preferred: true,
                    edits: vec![(
                        doc.path.clone(),
                        vec![TextEdit {
                            range: to_range(swap_span),
                            text: swap_text,
                        }],
                    )],
                    data: None,
                });
            }

            let (can_up, can_down) = can_move_widget_in_children(&doc.text, &span);
            for (allowed, dir_id, title) in [
                (can_up, "up", "Move widget up"),
                (can_down, "down", "Move widget down"),
            ] {
                if allowed {
                    actions.push(CodeAction {
                        title: title.into(),
                        kind: Some("refactor".into()),
                        preferred: false,
                        edits: Vec::new(),
                        data: Some(format!(
                            "move:{dir_id}:{}:{}",
                            selection.start.line, selection.start.character
                        )),
                    });
                }
            }

            if let Some(unwrapped) = remove_widget_wrapper(&doc.text, &span) {
                actions.push(CodeAction {
                    title: format!("Remove {} widget", span.name),
                    kind: Some("refactor".into()),
                    preferred: false,
                    edits: vec![(
                        doc.path.clone(),
                        vec![TextEdit {
                            range: to_range(span.span),
                            text: unwrapped,
                        }],
                    )],
                    data: None,
                });
            }

            actions.push(CodeAction {
                title: "Wrap with Widget...".into(),
                kind: Some("refactor".into()),
                preferred: false,
                edits: Vec::new(),
                data: Some(format!("wrap-custom:{}:{}", selection.start.line, selection.start.character)),
            });

            let push_wrap = |actions: &mut Vec<CodeAction>, kind: WrapKind, preferred: bool| {
                actions.push(CodeAction {
                    title: kind.title().into(),
                    kind: Some("refactor".into()),
                    preferred,
                    edits: Vec::new(),
                    data: Some(format!(
                        "wrap:{}:{}:{}",
                        kind.id(),
                        selection.start.line,
                        selection.start.character
                    )),
                });
            };

            for kind in WrapKind::ALL {
                push_wrap(
                    &mut actions,
                    kind,
                    matches!(kind, WrapKind::Container | WrapKind::Padding | WrapKind::Center),
                );
            }

            if let Some(spec) = self.cached_pubspec(&doc.path) {
                if spec.dependency("flutter_bloc").is_some() {
                    push_wrap(&mut actions, WrapKind::BlocBuilder, false);
                }
                if spec.dependency("flutter_riverpod").is_some()
                    || spec.dependency("hooks_riverpod").is_some()
                    || spec.dependency("provider").is_some()
                {
                    push_wrap(&mut actions, WrapKind::Consumer, false);
                }
            }
        }

        if let Some((span, text)) = convert_stateless_to_stateful(&doc.text, selection.start.line) {
            actions.push(CodeAction {
                title: "Convert to StatefulWidget".into(),
                kind: Some("refactor".into()),
                preferred: false,
                edits: vec![(
                    doc.path.clone(),
                    vec![TextEdit {
                        range: to_range(span),
                        text,
                    }],
                )],
                data: None,
            });
        } else if let Some((span, text)) = convert_stateful_to_stateless(&doc.text, selection.start.line) {
            actions.push(CodeAction {
                title: "Convert to StatelessWidget".into(),
                kind: Some("refactor".into()),
                preferred: false,
                edits: vec![(
                    doc.path.clone(),
                    vec![TextEdit {
                        range: to_range(span),
                        text,
                    }],
                )],
                data: None,
            });
        }

        actions
    }

    fn resolve_code_action(&mut self, doc: &Document, mut action: CodeAction) -> Result<CodeAction, Error> {
        let Some(data) = action.data.take() else {
            return Ok(action);
        };
        if let Some(coords) = data.strip_prefix("extract:")
            && let Some((line_s, col_s)) = coords.split_once(':')
            && let (Ok(line), Ok(col)) = (line_s.parse::<u32>(), col_s.parse::<u32>())
            && let Some(span) =
                self.cached_widget_at_cursor(&doc.path, doc.version, &doc.text, TextPos::new(line, col))
        {
            let name = host::input("New StatelessWidget name", Some("ExtractedWidget"))?
                .ok_or(Error::Cancelled)?;
            let (call, class_def) = extract_flutter_widget(&doc.text, &span, &name).map_err(|e| match e {
                ExtractError::InvalidName => Error::Invalid("Widget name must be PascalCase".into()),
                ExtractError::Unsafe(reason) => {
                    Error::Failed(format!("Cannot safely extract widget: {reason}"))
                }
            })?;
            let lines: Vec<&str> = doc.text.split('\n').collect();
            let last_line = lines.len().saturating_sub(1);
            let last_col =
                dart_core::utf16_len(lines[last_line].strip_suffix('\r').unwrap_or(lines[last_line]));
            let eof = Position::new(last_line as u32, last_col);
            action.edits = vec![(
                doc.path.clone(),
                vec![
                    TextEdit {
                        range: to_range(span.span),
                        text: call,
                    },
                    TextEdit {
                        range: Range::new(eof, eof),
                        text: class_def,
                    },
                ],
            )];
        } else if let Some(coords) = data.strip_prefix("wrap-custom:")
            && let Some((line_s, col_s)) = coords.split_once(':')
            && let (Ok(line), Ok(col)) = (line_s.parse::<u32>(), col_s.parse::<u32>())
            && let Some(span) =
                self.cached_widget_at_cursor(&doc.path, doc.version, &doc.text, TextPos::new(line, col))
        {
            let name = host::input("Wrapper widget name", Some("Widget"))?
                .ok_or(Error::Cancelled)?;
            let wrapped = wrap_with_custom_widget(&doc.text, &span, &name).map_err(|e| match e {
                ExtractError::InvalidName => Error::Invalid("Widget name must be PascalCase".into()),
                ExtractError::Unsafe(reason) => Error::Failed(reason),
            })?;
            action.edits = vec![(
                doc.path.clone(),
                vec![TextEdit {
                    range: to_range(span.span),
                    text: wrapped,
                }],
            )];
        } else if let Some(rest) = data.strip_prefix("wrap:")
            && let Some((kind_id, coords)) = rest.split_once(':')
            && let Some(kind) = WrapKind::from_id(kind_id)
            && let Some((line_s, col_s)) = coords.split_once(':')
            && let (Ok(line), Ok(col)) = (line_s.parse::<u32>(), col_s.parse::<u32>())
            && let Some(span) =
                self.cached_widget_at_cursor(&doc.path, doc.version, &doc.text, TextPos::new(line, col))
        {
            let wrapped = wrap_with_widget(&doc.text, &span, kind);
            action.edits = vec![(
                doc.path.clone(),
                vec![TextEdit {
                    range: to_range(span.span),
                    text: wrapped,
                }],
            )];
        } else if let Some(rest) = data.strip_prefix("move:")
            && let Some((dir_s, coords)) = rest.split_once(':')
            && let Some(dir) = match dir_s {
                "up" => Some(MoveDirection::Up),
                "down" => Some(MoveDirection::Down),
                _ => None,
            }
            && let Some((line_s, col_s)) = coords.split_once(':')
            && let (Ok(line), Ok(col)) = (line_s.parse::<u32>(), col_s.parse::<u32>())
            && let Some(span) =
                self.cached_widget_at_cursor(&doc.path, doc.version, &doc.text, TextPos::new(line, col))
            && let Some((move_span, move_text)) = move_widget_in_children(&doc.text, &span, dir)
        {
            action.edits = vec![(
                doc.path.clone(),
                vec![TextEdit {
                    range: to_range(move_span),
                    text: move_text,
                }],
            )];
        }
        Ok(action)
    }

    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        let Some(project) = host::project_of(&doc.path) else {
            return Vec::new();
        };
        let Ok(root_owned) = project.root() else {
            return Vec::new();
        };
        let root = root_owned.trim_end_matches('/');
        if is_pubspec(&doc.path) {
            let spec = self.cached_doc_pubspec(&doc.path, doc.version, &doc.text);
            for asset in &spec.assets {
                if pos_in_span(at, asset.span) {
                    let rel = asset.value.trim_start_matches('/');
                    if project.exists(rel).unwrap_or(false) {
                        return vec![Location {
                            path: format!("{root}/{rel}"),
                            range: Range::default(),
                        }];
                    }
                }
            }
        } else if is_dart(&doc.path, &doc.language) {
            let line = doc.text.lines().nth(at.line as usize).unwrap_or("");
            if let Some(candidate) = quoted_string_at(line, at.character)
                && project.exists(candidate).unwrap_or(false)
            {
                let is_standard_prefix =
                    candidate.starts_with("assets/") || candidate.starts_with("packages/");
                let is_declared_asset = is_standard_prefix
                    || self.cached_pubspec(&doc.path).is_some_and(|spec| {
                        spec.assets.iter().any(|a| {
                            let decl = a.value.trim_start_matches('/');
                            candidate == decl || (decl.ends_with('/') && candidate.starts_with(decl))
                        })
                    });
                if is_declared_asset {
                    return vec![Location {
                        path: format!("{root}/{candidate}"),
                        range: Range::default(),
                    }];
                }
            }
        }
        Vec::new()
    }

    fn line_markers(&mut self, doc: &Document) -> Vec<LineMarker> {
        if !is_dart(&doc.path, &doc.language) || !setting_bool("iconPreviews", true) {
            return Vec::new();
        }
        let mut markers = Vec::new();
        for icon in self.cached_icons(&doc.path, doc.version, &doc.text) {
            let tooltip = match icon.entry {
                Some(e) => format!("{} icon {} (U+{:04X})", e.family, icon.full_name, e.codepoint),
                None => format!("Flutter icon {}", icon.full_name),
            };
            markers.push(LineMarker {
                line: icon.span.start.line,
                icon: Some("flutter-widget".into()),
                tooltip,
                target: None,
            });
        }
        markers
    }
}

impl DiagnosticsProvider for crate::FlutterPlugin {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        if is_dart(&doc.path, &doc.language)
            && doc.text.contains("Icons.")
            && let Some(spec) = self.cached_pubspec(&doc.path)
            && spec.is_flutter_project()
            && spec.uses_material_design.is_some_and(|(enabled, _)| !enabled)
            && let Some(first_icon) = self
                .cached_icons(&doc.path, doc.version, &doc.text)
                .iter()
                .find(|i| i.full_name.starts_with("Icons."))
        {
            let mut diag = Diagnostic::new(
                to_range(first_icon.span),
                Severity::Warning,
                "Material `Icons.*` used while `flutter.uses-material-design` is false in pubspec.yaml",
            );
            diag.code = Some("uses_material_design_false".into());
            diag.source = Some("flutter".into());
            return vec![diag];
        }
        Vec::new()
    }
}

impl FileActions for crate::FlutterPlugin {
    fn file_actions(&mut self, doc: &Document, _selection: Range) -> Vec<FileAction> {
        if !is_dart(&doc.path, &doc.language) || doc.path.ends_with("_test.dart") {
            return Vec::new();
        }
        let Some(project) = host::project_of(&doc.path) else {
            return Vec::new();
        };
        let Some(spec) = self.cached_pubspec(&doc.path) else {
            return Vec::new();
        };
        if !spec.is_flutter_project() {
            return Vec::new();
        }
        let Ok(root_owned) = project.root() else {
            return Vec::new();
        };
        let root = root_owned.trim_end_matches('/');
        let rel = doc.path.strip_prefix(root).unwrap_or(&doc.path).trim_start_matches('/');
        let Some(inner) = rel.strip_prefix("lib/") else {
            return Vec::new();
        };
        let test_rel = format!("test/{}_widget_test.dart", inner.trim_end_matches(".dart"));
        if project.exists(&test_rel).unwrap_or(false) {
            return Vec::new();
        }
        let pkg = spec.name.map(|(n, _)| n).unwrap_or_else(|| "app".into());
        let stub = format!(
            "import 'package:flutter/material.dart';\nimport 'package:flutter_test/flutter_test.dart';\nimport 'package:{pkg}/{inner}';\n\nvoid main() {{\n  testWidgets('renders', (WidgetTester tester) async {{\n    await tester.pumpWidget(const MaterialApp(home: Scaffold()));\n  }});\n}}\n"
        );
        vec![FileAction {
            title: format!("Create Flutter widget test ({test_rel})"),
            kind: Some("refactor".into()),
            preferred: false,
            operations: vec![FileOperation::Create {
                path: test_rel.clone(),
                text: stub,
                overwrite: false,
            }],
            edits: Vec::new(),
            open: Some(format!("{root}/{test_rel}")),
            data: None,
        }]
    }
}

pub(crate) fn collect_declared_assets(project: &openidea_plugin::Project, spec: &Pubspec) -> Vec<String> {
    let root_prefix = project
        .root()
        .ok()
        .map(|r| format!("{}/", r.trim_end_matches('/')));
    let mut assets = Vec::new();
    for entry in &spec.assets {
        if entry.is_font {
            continue;
        }
        let rel = entry.value.trim_start_matches('/');
        if rel.ends_with('/') {
            if let Ok(files) = project.find_files(&format!("{rel}**"), 80) {
                for f in files {
                    let norm = root_prefix
                        .as_deref()
                        .and_then(|rp| f.strip_prefix(rp))
                        .unwrap_or(&f)
                        .trim_start_matches('/');
                    if norm.starts_with(rel) {
                        assets.push(norm.to_owned());
                    }
                }
            }
        } else if project.exists(rel).unwrap_or(false) {
            assets.push(rel.to_owned());
        }
    }
    assets.sort();
    assets.dedup();
    assets
}

fn inside_string_prefix(before: &str) -> Option<(usize, &str)> {
    let bytes = before.as_bytes();
    let mut i = 0usize;
    let mut open_quote: Option<(u8, usize)> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match open_quote {
            Some((q, _)) => {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    open_quote = None;
                }
            }
            None => {
                if b == b'\'' || b == b'"' {
                    open_quote = Some((b, i));
                }
            }
        }
        i += 1;
    }
    open_quote.map(|(_, q_idx)| (q_idx, &before[q_idx + 1..]))
}

fn ident_prefix_before_cursor(before: &str) -> Option<(usize, &str)> {
    if inside_string_prefix(before).is_some() || in_line_comment(before) {
        return None;
    }
    let bytes = before.as_bytes();
    let mut start = bytes.len();
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    let prefix = &before[start..];
    if prefix.len() < 2
        || !prefix
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    if start > 0 && bytes[start - 1] == b'.' {
        return None;
    }
    Some((start, prefix))
}

fn in_line_comment(before: &str) -> bool {
    let bytes = before.as_bytes();
    let mut i = 0usize;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' {
                    i += 2;
                    continue;
                }
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'\'' || b == b'"' {
                    quote = Some(b);
                } else if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

pub(crate) fn collect_import_statements(text: &str) -> Vec<(u32, String)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut line = 0u32;
    let mut imports = Vec::new();

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if b == b'\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    line += 1;
                }
                i += 1;
            }
            if i + 1 >= len && i < len && bytes[i] == b'\n' {
                line += 1;
            }
            i = (i + 2).min(len);
            continue;
        }
        let is_import = bytes[i..].starts_with(b"import")
            && bytes
                .get(i + 6)
                .is_some_and(|c| c.is_ascii_whitespace() || *c == b'\'' || *c == b'"');
        let is_directive = is_import
            || ["library", "export", "part"].iter().any(|kw| {
                bytes[i..].starts_with(kw.as_bytes())
                    && bytes
                        .get(i + kw.len())
                        .is_some_and(|c| c.is_ascii_whitespace() || *c == b';')
            });
        if !is_directive {
            break;
        }
        let start = i;
        let mut quote: Option<u8> = None;
        while i < len {
            let c = bytes[i];
            match quote {
                Some(q) => {
                    if c == b'\\' {
                        if let Some(&next) = bytes.get(i + 1)
                            && next == b'\n'
                        {
                            line += 1;
                        }
                        i = (i + 2).min(len);
                        continue;
                    }
                    if c == q {
                        quote = None;
                    }
                }
                None => {
                    if c == b'\'' || c == b'"' {
                        quote = Some(c);
                    } else if c == b';' {
                        if is_import {
                            imports.push((line, text[start..=i].to_owned()));
                        }
                        i += 1;
                        break;
                    }
                }
            }
            if c == b'\n' {
                line += 1;
            }
            i += 1;
        }
    }
    imports
}

fn import_insert_position(imports: &[(u32, String)]) -> Position {
    imports
        .last()
        .map(|(line, _)| Position::new(line + 1, 0))
        .unwrap_or_else(|| Position::new(0, 0))
}

fn already_imports_flutter_gen(imports: &[(u32, String)], import_uri: &str, file_name: &str) -> bool {
    let slash_file = format!("/{file_name}");
    imports.iter().any(|(_, stmt)| {
        stmt.contains(import_uri)
            || stmt.contains(&slash_file)
            || stmt.contains(&format!("'{file_name}'"))
            || stmt.contains(&format!("\"{file_name}\""))
    })
}

fn quoted_string_at(line: &str, col: u32) -> Option<&str> {
    let byte_col = dart_core::utf16_col_to_byte(line, col);
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b {
                    let end = i;
                    if byte_col >= start && byte_col <= end {
                        let inner = &line[start + 1..end];
                        if !inner.is_empty() {
                            return Some(inner);
                        }
                    }
                    break;
                }
                i += 1;
            }
        }
        i += 1;
    }
    None
}
