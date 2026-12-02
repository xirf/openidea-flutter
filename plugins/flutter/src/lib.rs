//! `xirf.flutter` — OpenIDEA plugin porting Flutter IntelliJ support.

mod commands;
mod editor;
mod execution;
mod highlighting;
mod mcp;
mod views;

use dart_core::cli::{DeviceEntry, DoctorSection, EmulatorEntry};
use dart_core::dart_syntax::{DartToken, RunnableEntry, find_runnables, flutter_overlay_semantic_tokens};
use dart_core::flutter_catalog::{
    FlutterColorMatch, FlutterIconMatch, find_flutter_colors, find_flutter_icons,
};
use dart_core::flutter_widgets::{
    ClosingLabel, WidgetSpan, closing_labels_from, scan_widget_calls_with_index,
    widget_at_cursor_in,
};
use dart_core::pubspec::Pubspec;
use dart_core::test_json::TestJsonParser;
use dart_core::{DocCache, LineIndex, TextPos};
use openidea_plugin::{
    ConsoleRule, Context, Error, Event, EventKind, Invocation, Plugin, host, register_plugin,
};
use std::collections::HashMap;

#[derive(Default)]
pub struct FlutterDocScan {
    pub line_index: Option<LineIndex>,
    pub widget_calls: Option<Vec<WidgetSpan>>,
    pub runnables: Option<Vec<RunnableEntry>>,
    pub colors: Option<Vec<FlutterColorMatch>>,
    pub icons: Option<Vec<FlutterIconMatch>>,
    pub imports: Option<Vec<(u32, String)>>,
    pub pubspec: Option<Pubspec>,
    pub flutter_tokens: Option<Vec<DartToken>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlutterGenSymbol {
    pub name: String,
    pub file_name: String,
    pub import_uri: String,
    pub doc: String,
}

#[derive(Default)]
pub struct FlutterPlugin {
    pub devices: Vec<DeviceEntry>,
    pub emulators: Vec<EmulatorEntry>,
    pub doctor: Vec<DoctorSection>,
    pub test_parser: TestJsonParser,
    pub last_test_config: Option<String>,
    pub test_prefix: Vec<String>,
    pub pubspec_cache: HashMap<String, Option<Pubspec>>,
    pub asset_cache: HashMap<String, Vec<String>>,
    pub flutter_gen_cache: HashMap<String, Vec<FlutterGenSymbol>>,
    pub doc_cache: DocCache<FlutterDocScan>,
}

impl FlutterPlugin {
    pub fn invalidate_project_caches(&mut self) {
        self.pubspec_cache.clear();
        self.asset_cache.clear();
        self.flutter_gen_cache.clear();
    }

    pub fn cached_pubspec(&mut self, path: &str) -> Option<Pubspec> {
        let project = host::project_of(path)?;
        let root = project.root().ok()?;
        if let Some(cached) = self.pubspec_cache.get(&root) {
            return cached.clone();
        }
        let parsed = project
            .read_file("pubspec.yaml")
            .ok()
            .map(|yaml| Pubspec::parse(&yaml));
        self.pubspec_cache.insert(root, parsed.clone());
        parsed
    }

    pub fn cached_declared_assets(&mut self, path: &str) -> Vec<String> {
        let Some(project) = host::project_of(path) else {
            return Vec::new();
        };
        let Ok(root) = project.root() else {
            return Vec::new();
        };
        if let Some(cached) = self.asset_cache.get(&root) {
            return cached.clone();
        }
        let Some(spec) = self.cached_pubspec(path) else {
            return Vec::new();
        };
        let assets = editor::collect_declared_assets(&project, &spec);
        self.asset_cache.insert(root, assets.clone());
        assets
    }

    pub fn cached_flutter_gen_symbols(&mut self, path: &str) -> Vec<FlutterGenSymbol> {
        let Some(project) = host::project_of(path) else {
            return Vec::new();
        };
        let Ok(root) = project.root() else {
            return Vec::new();
        };
        if let Some(cached) = self.flutter_gen_cache.get(&root) {
            return cached.clone();
        }
        let Some(spec) = self.cached_pubspec(path) else {
            return Vec::new();
        };
        let Some((pkg, _)) = &spec.name else {
            self.flutter_gen_cache.insert(root, Vec::new());
            return Vec::new();
        };

        let raw_dir = spec.flutter_gen_output.as_deref().unwrap_or("lib/gen/");
        let norm_dir = raw_dir.replace('\\', "/");
        let trimmed_dir = norm_dir.trim_start_matches("./").trim_matches('/');
        let under_lib = if trimmed_dir == "lib" {
            Some("")
        } else {
            trimmed_dir.strip_prefix("lib/")
        };

        let mut symbols = Vec::new();
        if let Some(under_lib) = under_lib {
            for file_name in ["assets.gen.dart", "fonts.gen.dart", "colors.gen.dart"] {
                let file_rel = if under_lib.is_empty() {
                    format!("lib/{file_name}")
                } else {
                    format!("lib/{under_lib}/{file_name}")
                };
                let import_uri = if under_lib.is_empty() {
                    format!("package:{pkg}/{file_name}")
                } else {
                    format!("package:{pkg}/{under_lib}/{file_name}")
                };
                if let Ok(content) = project.read_file(&file_rel) {
                    symbols.extend(extract_flutter_gen_symbols(&content, file_name, &import_uri));
                }
            }
        }

        self.flutter_gen_cache.insert(root, symbols.clone());
        symbols
    }

    pub fn cached_runnables(&mut self, path: &str, version: u64, text: &str) -> &[RunnableEntry] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.runnables.get_or_insert_with(|| find_runnables(text))
    }

    pub fn cached_colors(&mut self, path: &str, version: u64, text: &str) -> &[FlutterColorMatch] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.colors.get_or_insert_with(|| find_flutter_colors(text))
    }

    pub fn cached_icons(&mut self, path: &str, version: u64, text: &str) -> &[FlutterIconMatch] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.icons.get_or_insert_with(|| find_flutter_icons(text))
    }

    pub fn cached_widget_at_cursor(
        &mut self,
        path: &str,
        version: u64,
        text: &str,
        pos: TextPos,
    ) -> Option<WidgetSpan> {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        let idx = entry.line_index.get_or_insert_with(|| LineIndex::new(text));
        let calls = entry
            .widget_calls
            .get_or_insert_with(|| scan_widget_calls_with_index(text, idx));
        widget_at_cursor_in(text, idx, calls, pos)
    }

    pub fn cached_closing_labels(
        &mut self,
        path: &str,
        version: u64,
        text: &str,
        min_lines: u32,
    ) -> Vec<ClosingLabel> {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        let idx = entry.line_index.get_or_insert_with(|| LineIndex::new(text));
        let calls = entry
            .widget_calls
            .get_or_insert_with(|| scan_widget_calls_with_index(text, idx));
        closing_labels_from(text, idx, calls, min_lines)
    }

    pub fn cached_imports(&mut self, path: &str, version: u64, text: &str) -> &[(u32, String)] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry
            .imports
            .get_or_insert_with(|| editor::collect_import_statements(text))
    }

    pub fn cached_doc_pubspec(&mut self, path: &str, version: u64, text: &str) -> &Pubspec {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.pubspec.get_or_insert_with(|| Pubspec::parse(text))
    }

    pub fn cached_flutter_tokens(&mut self, path: &str, version: u64, text: &str) -> &[DartToken] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry
            .flutter_tokens
            .get_or_insert_with(|| flutter_overlay_semantic_tokens(text))
    }
}

fn extract_flutter_gen_symbols(
    content: &str,
    file_name: &str,
    import_uri: &str,
) -> Vec<FlutterGenSymbol> {
    let mut out = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    let mut i = 0usize;

    while i < lines.len() {
        let trimmed = lines[i].trim();
        let after_mods = trimmed
            .strip_prefix("abstract ")
            .unwrap_or(trimmed)
            .strip_prefix("final ")
            .unwrap_or_else(|| trimmed.strip_prefix("abstract ").unwrap_or(trimmed));
        if let Some(rest) = after_mods.strip_prefix("class ") {
            let name: String = rest
                .trim_start()
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty()
                && !name.starts_with('$')
                && !name.starts_with('_')
                && !matches!(
                    name.as_str(),
                    "AssetGenImage"
                        | "AssetGenImageAnimation"
                        | "SvgGenImage"
                        | "LottieGenImage"
                        | "RiveGenImage"
                )
            {
                let mut members = Vec::new();
                let mut j = i + 1;
                while j < lines.len() {
                    let body_line = lines[j];
                    if body_line.starts_with('}') {
                        break;
                    }
                    let body_trimmed = body_line.trim();
                    if let Some(before_eq) = body_trimmed.strip_prefix("static const ").and_then(|s| s.split('=').next())
                        && let Some(member) = before_eq.split_whitespace().last()
                    {
                        let clean_member = member.trim_end_matches(';');
                        if !clean_member.is_empty() && members.len() < 12 {
                            members.push(clean_member.to_owned());
                        }
                    }
                    j += 1;
                }
                let mut doc = format!("**{name}** (`{import_uri}`)");
                if !members.is_empty() {
                    doc.push_str("\n\nMembers:\n");
                    for m in &members {
                        doc.push_str(&format!("- `{name}.{m}`\n"));
                    }
                }
                out.push(FlutterGenSymbol {
                    name,
                    file_name: file_name.to_owned(),
                    import_uri: import_uri.to_owned(),
                    doc,
                });
                i = j;
                continue;
            }
        }
        i += 1;
    }

    out
}

impl Plugin for FlutterPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        let _ = host::subscribe(EventKind::FileSaved);
        let _ = host::set_console_rules(&[
            ConsoleRule::new(r"════════ Exception caught by [^═]+")
                .foreground("red")
                .style("bold"),
            ConsoleRule::new(r"A RenderFlex overflowed by [^\n]+")
                .foreground("yellow")
                .style("bold"),
            ConsoleRule::new(r"(Hot reload performed|Reloaded \d+ of \d+ libraries|Restarted application)")
                .foreground("green")
                .style("bold"),
            ConsoleRule::new(r"package:flutter/[^:\s)]+\.dart:\d+:\d+")
                .foreground("cyan")
                .style("underline"),
        ]);
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        ctx: &Invocation,
        arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "pub-get" => {
                let res = commands::run_flutter_pub(ctx, "get");
                self.invalidate_project_caches();
                res
            }
            "pub-upgrade" => {
                let res = commands::run_flutter_pub(ctx, "upgrade");
                self.invalidate_project_caches();
                res
            }
            "pub-outdated" => commands::run_flutter_pub(ctx, "outdated"),
            "clean" => {
                let res = commands::run_simple(ctx, "flutter clean", &["clean"]);
                self.invalidate_project_caches();
                res
            }
            "doctor" => commands::run_doctor(self, ctx),
            "gen-l10n" => commands::run_simple(ctx, "flutter gen-l10n", &["gen-l10n"]),
            "upgrade" => commands::run_simple(ctx, "flutter upgrade", &["upgrade"]),
            "build-apk" => commands::run_build(ctx, "apk"),
            "build-appbundle" => commands::run_build(ctx, "appbundle"),
            "build-ios" => commands::run_build(ctx, "ios"),
            "build-ipa" => commands::run_build(ctx, "ipa"),
            "build-web" => commands::run_build(ctx, "web"),
            "build-macos" => commands::run_build(ctx, "macos"),
            "build-linux" => commands::run_build(ctx, "linux"),
            "build-windows" => commands::run_build(ctx, "windows"),
            "build-pick" => commands::pick_and_build(ctx),
            "run-profile" => commands::run_launch_mode(ctx, "profile"),
            "run-release" => commands::run_launch_mode(ctx, "release"),
            "attach" => commands::run_attach(ctx),
            "test" | "run-widget-test" => commands::run_flutter_test(ctx, arg),
            "widget-preview" => commands::run_widget_preview(ctx),
            "launch-emulator" => commands::launch_emulator(self, ctx),
            "extract-widget" => commands::extract_widget_command(ctx),
            "open-devtools-browser" => commands::open_devtools_browser(ctx),
            _ => Err(Error::NotFound(format!("unknown Flutter command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        for ev in events {
            if let Event::FileSaved(path) = ev {
                if path.ends_with("pubspec.yaml") {
                    self.invalidate_project_caches();
                    host::refresh_view(views::FLUTTER_TOOLS_VIEW);
                } else if path.ends_with(".gen.dart") {
                    self.flutter_gen_cache.clear();
                }
            }
        }
    }
}

register_plugin!(
    FlutterPlugin,
    providers,
    semantic_tokens,
    inlay_hints,
    hover,
    diagnostics,
    file_actions,
    language_features,
    launch_configurations,
    test_results,
    views,
    mcp
);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::diagnostics::DiagnosticsProvider;
    use openidea_plugin::hover::HoverProvider;
    use openidea_plugin::inlay_hints::{Document as InlayDoc, InlayHints};
    use openidea_plugin::language_features::{Document as LfDoc, LanguageFeatures};
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::providers::{Document, Providers};
    use openidea_plugin::semantic_tokens::SemanticTokens;
    use openidea_plugin::views::{ViewEvent, Views};
    use openidea_plugin::{LaunchConfigurations, McpProvider, PluginTestEvent, Position, Range, TestResults};

    const SAMPLE_WIDGET: &str = "\
import 'package:flutter/material.dart';

class CounterCard extends StatelessWidget {
  const CounterCard({super.key});

  @override
  Widget build(BuildContext context) {
    return Container(
      color: Colors.blue,
      child: const Icon(
        Icons.favorite,
      ),
    );
  }
}
";

    #[test]
    fn activates_and_emits_closing_labels_colors_icons_and_hover() {
        let host = MockHost::install().with_capabilities(&["events", "project.read"]);
        let mut plugin = FlutterPlugin::default();
        plugin.activate(&Context::default()).unwrap();
        assert_eq!(host.console_rules().len(), 4);

        let inlay_doc = InlayDoc {
            path: "/app/lib/counter.dart".into(),
            language: "dart".into(),
            version: 1,
            text: SAMPLE_WIDGET.into(),
        };
        let inlay_range = Range::new(Position::new(0, 0), Position::new(20, 0));
        assert!(plugin.inlay_hints(&inlay_doc, inlay_range).is_empty());

        host.set_setting("closingLabels", "true");
        let hints = plugin.inlay_hints(&inlay_doc, inlay_range);
        assert!(hints.iter().any(|h| h.label == " // Icon"));
        assert!(hints.iter().any(|h| h.label == " // Container"));

        let colors = plugin.colors(&LfDoc {
            path: "/app/lib/counter.dart".into(),
            language: "dart".into(),
            version: 1,
            text: SAMPLE_WIDGET.into(),
        });
        assert_eq!(colors.len(), 1);
        assert!(colors[0].blue > 0.9);

        let hover = plugin
            .hover(
                &Document {
                    path: "/app/lib/counter.dart".into(),
                    language: "dart".into(),
                    version: 1,
                    text: SAMPLE_WIDGET.into(),
                },
                Position::new(10, 10),
            )
            .unwrap();
        assert!(hover.markdown.contains("Material Icon") && hover.markdown.contains("Icons.favorite"));

        let tokens = plugin.semantic_tokens(&openidea_plugin::semantic_tokens::Document {
            path: "/app/lib/counter.dart".into(),
            language: "dart".into(),
            version: 1,
            text: SAMPLE_WIDGET.into(),
        });
        assert!(!tokens.is_empty());
    }

    #[test]
    fn provides_completions_widget_code_actions_and_state_conversion() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/app"));
        let mut plugin = FlutterPlugin::default();

        let icon_items = plugin.completion(
            &Document {
                path: "/app/lib/main.dart".into(),
                language: "dart".into(),
                version: 1,
                text: "Icon(Icons.".into(),
            },
            Position::new(0, 11),
            Some("."),
        );
        assert!(icon_items.iter().any(|i| i.label == "favorite"));

        let doc = Document {
            path: "/app/lib/counter.dart".into(),
            language: "dart".into(),
            version: 1,
            text: SAMPLE_WIDGET.into(),
        };
        let actions = plugin.code_actions(&doc, Range::new(Position::new(9, 14), Position::new(9, 14)));
        let pad_action = actions
            .iter()
            .find(|a| a.title == "Wrap with Padding")
            .expect("Wrap with Padding")
            .clone();
        assert!(pad_action.edits.is_empty());
        assert!(pad_action.data.as_deref().is_some_and(|d| d.starts_with("wrap:padding:")));
        let pad_resolved = plugin.resolve_code_action(&doc, pad_action).unwrap();
        assert_eq!(pad_resolved.edits.len(), 1);
        assert!(pad_resolved.edits[0].1[0].text.starts_with("Padding(\n"));
        assert!(pad_resolved.edits[0].1[0].text.contains("const Icon("));
        assert!(actions.iter().any(|a| a.title.starts_with("Extract Flutter Widget")));
        assert!(actions.iter().any(|a| a.title == "Convert to StatefulWidget"));

        let extract = actions
            .iter()
            .find(|a| a.title.starts_with("Extract Flutter Widget"))
            .unwrap()
            .clone();
        host.answer_next_prompt(Some(&["HeartIcon"]));
        let resolved = plugin.resolve_code_action(&doc, extract).unwrap();
        assert_eq!(resolved.edits[0].1.len(), 2);
        assert!(resolved.edits[0].1[1].text.contains("class HeartIcon extends StatelessWidget"));
    }

    #[test]
    fn renders_flutter_view_launch_configs_and_test_tree() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:flutter"]);
        host.set_project_root(Some("/app"));
        host.add_file(
            "pubspec.yaml",
            "name: my_flutter_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );
        host.add_dir("integration_test");

        let mut plugin = FlutterPlugin::default();
        let configs = plugin.launch_configurations("/app");
        assert!(configs.iter().any(|c| c.config.id == "flutter-test"));
        assert!(configs.iter().any(|c| c.config.id == "flutter-run-profile"));
        assert!(configs.iter().any(|c| c.config.id == "flutter-integration-test"));

        let evs = plugin.parse(
            "flutter-test",
            "{\"type\":\"testStart\",\"test\":{\"id\":1,\"name\":\"renders counter\"}}\n{\"type\":\"testDone\",\"testID\":1,\"result\":\"success\",\"hidden\":false}\n",
        );
        assert!(matches!(&evs[..], [PluginTestEvent::TestStarted(_), PluginTestEvent::Passed(_)]));

        let view = plugin.render(views::FLUTTER_TOOLS_VIEW, None, &host.invocation()).unwrap();
        assert!(view.status.unwrap().contains("my_flutter_app"));
        plugin
            .handle(views::FLUTTER_TOOLS_VIEW, ViewEvent::Button("refresh".into()), &host.invocation())
            .unwrap();
    }

    #[test]
    fn validates_manifest_and_json_assets() {
        let manifest = include_str!("../plugin.toml");
        assert!(manifest.contains("id = \"xirf.flutter\""));
        assert!(manifest.contains("id = \"xirf.dart\""));

        let blocks: Vec<String> = manifest
            .split("[[contributes.providers]]")
            .skip(1)
            .map(|chunk| {
                chunk
                    .lines()
                    .take_while(|l| {
                        let t = l.trim();
                        !t.starts_with('[')
                    })
                    .filter(|l| !l.trim_start().starts_with('#'))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        assert!(!blocks.is_empty());
        let dart_blocks: Vec<&String> = blocks.iter().filter(|b| b.contains("\"dart\"")).collect();
        let yaml_blocks: Vec<&String> = blocks.iter().filter(|b| b.contains("\"yaml\"")).collect();
        assert!(!dart_blocks.is_empty());
        assert!(!yaml_blocks.is_empty());
        for b in &dart_blocks {
            assert!(!b.contains("\"document-links\""));
        }
        assert!(yaml_blocks.iter().any(|b| b.contains("\"document-links\"")));
        for b in &yaml_blocks {
            for kind in [
                "\"code-actions\"",
                "\"line-markers\"",
                "\"semantic-tokens\"",
                "\"inlay-hints\"",
                "\"hover\"",
                "\"diagnostics\"",
                "\"colors\"",
                "\"gutter-actions\"",
            ] {
                assert!(!b.contains(kind), "yaml block should not register {kind}");
            }
        }

        for raw in [
            include_str!("../settings/sdk.schema.json"),
            include_str!("../settings/editor.schema.json"),
            include_str!("../mcp/flutter_doctor.schema.json"),
            include_str!("../mcp/flutter_devices.schema.json"),
        ] {
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert!(v.is_object());
        }
        let snippets: serde_json::Value = serde_json::from_str(include_str!("../snippets/flutter.json")).unwrap();
        for (_, entry) in snippets.as_object().unwrap() {
            let obj = entry.as_object().unwrap();
            assert!(obj.contains_key("prefix") && obj.contains_key("body"));
            assert!(obj.keys().all(|k| matches!(k.as_str(), "prefix" | "body" | "description")));
        }

        let host = MockHost::install().with_capabilities(&["project.read", "process:flutter"]);
        host.set_project_root(Some("/app"));
        let mut plugin = FlutterPlugin::default();
        assert!(plugin.call("unknown", "{}", &host.invocation()).is_err());
    }

    #[test]
    fn extract_widget_command_captures_local_variables_and_declines_unsafe() {
        // 1. Regression check: free local `message` must be captured via field + constructor arg (non-const call).
        let src = "\
import 'package:flutter/material.dart';

class Home extends StatelessWidget {
  const Home({super.key});

  @override
  Widget build(BuildContext context) {
    final message = 'hello';
    return Text(message);
  }
}
";
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "editor.write",
        ]);
        host.set_project_root(Some("/app"));
        host.open_editor("/app/lib/home.dart", "dart", src, &[(8, 12, 8, 12)]);
        host.answer_next_prompt(Some(&["Greeting"]));

        let mut plugin = FlutterPlugin::default();
        plugin
            .run_command("extract-widget", &host.invocation(), None)
            .unwrap();
        let updated = host.editor_text();
        assert!(updated.contains("return Greeting(message: message);"));
        assert!(!updated.contains("return const Greeting("));
        assert!(updated.contains("class Greeting extends StatelessWidget"));
        assert!(updated.contains("const Greeting({super.key, required this.message});"));
        assert!(updated.contains("final String message;"));

        // 2. Unsafe extraction declines without modifying the editor and hides the code action.
        let unsafe_src = "\
import 'package:flutter/material.dart';

class Home extends StatelessWidget {
  const Home({super.key});

  @override
  Widget build(BuildContext context) {
    final message = compute();
    return Text(message);
  }
}
";
        host.open_editor("/app/lib/home.dart", "dart", unsafe_src, &[(8, 12, 8, 12)]);
        assert!(
            plugin
                .run_command("extract-widget", &host.invocation(), None)
                .is_err()
        );
        assert_eq!(host.editor_text(), unsafe_src);

        let actions = plugin.code_actions(
            &Document {
                path: "/app/lib/home.dart".into(),
                language: "dart".into(),
                version: 1,
                text: unsafe_src.into(),
            },
            Range::new(Position::new(8, 12), Position::new(8, 12)),
        );
        assert!(!actions.iter().any(|a| a.title.starts_with("Extract Flutter Widget")));
    }

    #[test]
    fn fvm_select_tests_expanded_widget_actions_assets_and_test_lenses() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "editor.write",
            "process:flutter",
            "process:fvm",
        ]);
        host.set_project_root(Some("/app"));
        host.add_dir(".fvm");
        host.add_file(
            "pubspec.yaml",
            "name: my_app\ndependencies:\n  flutter:\n    sdk: flutter\n  flutter_bloc: ^8.0.0\nflutter:\n  assets:\n    - images/\n",
        );
        host.add_file("images/logo.png", "png");

        let mut plugin = FlutterPlugin::default();
        let configs = plugin.launch_configurations("/app");
        let ft = configs.iter().find(|c| c.config.id == "flutter-test").unwrap();
        assert_eq!(ft.config.program, "fvm");
        assert_eq!(ft.config.args, vec!["flutter", "test", "--machine"]);

        // select_tests preserves FVM prefix
        let filtered = plugin
            .select_tests("flutter-test", &[vec!["test/widget_test.dart".into(), "renders".into()]])
            .unwrap();
        assert_eq!(
            filtered,
            vec!["flutter", "test", "--machine", "--plain-name", "renders"]
        );

        // Code actions: Row/Column swap, Move up/down, Wrap with Widget..., conditional BlocBuilder
        let widget_src = "\
import 'package:flutter/material.dart';

class Demo extends StatelessWidget {
  @override
  Widget build(BuildContext context) {
    return Row(
      children: [
        Text('A'),
        Text('B'),
      ],
    );
  }
}
";
        let doc = Document {
            path: "/app/lib/demo.dart".into(),
            language: "dart".into(),
            version: 1,
            text: widget_src.into(),
        };
        let row_actions = plugin.code_actions(&doc, Range::new(Position::new(5, 13), Position::new(5, 13)));
        assert!(row_actions.iter().any(|a| a.title == "Convert to Column"));
        let bloc_wrap = row_actions
            .iter()
            .find(|a| a.title == "Wrap with BlocBuilder")
            .expect("Wrap with BlocBuilder")
            .clone();
        assert!(bloc_wrap.edits.is_empty());
        let scroll_wrap = row_actions
            .iter()
            .find(|a| a.title == "Wrap with SingleChildScrollView")
            .expect("Wrap with SingleChildScrollView");
        assert!(scroll_wrap.edits.is_empty());
        let bloc_resolved = plugin.resolve_code_action(&doc, bloc_wrap).unwrap();
        assert!(bloc_resolved.edits[0].1[0].text.starts_with("BlocBuilder<SubjectBloc, SubjectState>(\n"));

        let wrap_custom = row_actions
            .iter()
            .find(|a| a.title == "Wrap with Widget...")
            .unwrap()
            .clone();
        host.answer_next_prompt(Some(&["CustomShell"]));
        let resolved = plugin.resolve_code_action(&doc, wrap_custom).unwrap();
        assert!(resolved.edits[0].1[0].text.starts_with("CustomShell(\n"));

        let first_child_actions =
            plugin.code_actions(&doc, Range::new(Position::new(7, 10), Position::new(7, 10)));
        let move_down = first_child_actions
            .iter()
            .find(|a| a.title == "Move widget down")
            .expect("Move widget down")
            .clone();
        assert!(move_down.edits.is_empty());
        assert!(!first_child_actions.iter().any(|a| a.title == "Move widget up"));
        let move_resolved = plugin.resolve_code_action(&doc, move_down).unwrap();
        let moved_text = &move_resolved.edits[0].1[0].text;
        assert!(moved_text.find("Text('B')").unwrap() < moved_text.find("Text('A')").unwrap());

        // Asset completion & Go-to-Definition for custom declared asset dir
        let asset_items = plugin.completion(
            &Document {
                path: "/app/lib/demo.dart".into(),
                language: "dart".into(),
                version: 1,
                text: "Image.asset('images/".into(),
            },
            Position::new(0, 20),
            Some("/"),
        );
        assert!(asset_items.iter().any(|i| i.label == "images/logo.png"));

        let defs = plugin.definition(
            &Document {
                path: "/app/lib/demo.dart".into(),
                language: "dart".into(),
                version: 1,
                text: "Image.asset('images/logo.png')".into(),
            },
            Position::new(0, 16),
        );
        assert_eq!(defs.len(), 1);
        assert_eq!(defs[0].path, "/app/images/logo.png");

        // FlutterPlugin owns test() and testWidgets() lenses in Flutter projects
        let test_src = "\
void main() {
  test('unit', () {});
  testWidgets('widget', (t) async {});
}
";
        let lenses = plugin.code_lenses(&LfDoc {
            path: "/app/test/demo_test.dart".into(),
            language: "dart".into(),
            version: 1,
            text: test_src.into(),
        });
        assert_eq!(lenses.len(), 2);
        assert!(lenses.iter().all(|l| l.command == "run-widget-test"));
    }

    #[test]
    fn splits_device_vs_emulator_refresh_and_caches_pubspec_until_saved() {
        let host = MockHost::install().with_capabilities(&["project.read", "events", "process:flutter"]);
        host.set_project_root(Some("/app"));
        host.add_file(
            "pubspec.yaml",
            "name: my_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );

        let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let calls_ref = calls.clone();
        host.on_process("flutter", move |args, _| {
            calls_ref.lock().unwrap().push(args.to_vec());
            if args.first().map(String::as_str) == Some("devices") {
                Ok(openidea_plugin::ProcessOutput {
                    status: Some(0),
                    stdout: r#"[{"id":"macos","name":"macOS","targetPlatform":"darwin","emulator":false,"isSupported":true}]"#.into(),
                    stderr: String::new(),
                })
            } else {
                Ok(openidea_plugin::ProcessOutput {
                    status: Some(0),
                    stdout: "Pixel_8 • Pixel 8 • Google • android\n".into(),
                    stderr: String::new(),
                })
            }
        });

        let mut plugin = FlutterPlugin::default();
        plugin
            .handle(
                views::FLUTTER_TOOLS_VIEW,
                ViewEvent::Activate("cmd:refresh-devices".into()),
                &host.invocation(),
            )
            .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 1);
        assert_eq!(calls.lock().unwrap()[0], vec!["devices", "--machine"]);
        assert_eq!(plugin.devices.len(), 1);
        assert!(plugin.emulators.is_empty());

        plugin
            .handle(
                views::FLUTTER_TOOLS_VIEW,
                ViewEvent::Activate("cmd:refresh-emulators".into()),
                &host.invocation(),
            )
            .unwrap();
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert_eq!(calls.lock().unwrap()[1], vec!["emulators"]);
        assert_eq!(plugin.emulators.len(), 1);

        // Pubspec cache persists across provider calls and invalidates on pubspec FileSaved
        let doc = Document {
            path: "/app/lib/main.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "Container(child: const Text('hi'))".into(),
        };
        let initial_actions = plugin.code_actions(&doc, Range::new(Position::new(0, 2), Position::new(0, 2)));
        assert!(!initial_actions.iter().any(|a| a.title == "Wrap with BlocBuilder"));

        host.add_file(
            "pubspec.yaml",
            "name: my_app\ndependencies:\n  flutter:\n    sdk: flutter\n  flutter_bloc: ^8.0.0\n",
        );
        let still_cached = plugin.code_actions(&doc, Range::new(Position::new(0, 2), Position::new(0, 2)));
        assert!(!still_cached.iter().any(|a| a.title == "Wrap with BlocBuilder"));

        plugin.handle_events(&[Event::FileSaved("/app/pubspec.yaml".into())], &host.invocation());
        let refreshed_actions = plugin.code_actions(&doc, Range::new(Position::new(0, 2), Position::new(0, 2)));
        assert!(refreshed_actions.iter().any(|a| a.title == "Wrap with BlocBuilder"));
    }

    #[test]
    fn completes_flutter_gen_symbols_with_auto_import_and_skips_when_already_imported() {
        let host = MockHost::install().with_capabilities(&["project.read", "events"]);
        host.set_project_root(Some("/app"));
        host.add_file(
            "pubspec.yaml",
            "name: my_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );
        host.add_file(
            "lib/gen/assets.gen.dart",
            "\
class AssetGenImage { const AssetGenImage(); }

abstract final class Assets {
  static const $AssetsImagesGen images = $AssetsImagesGen();
  static const String shorebird = 'shorebird.yaml';
}
",
        );
        host.add_file(
            "lib/gen/fonts.gen.dart",
            "\
abstract final class FontFamily {
  static const String inter = 'Inter';
}
",
        );

        let mut plugin = FlutterPlugin::default();
        let unimported = Document {
            path: "/app/lib/home.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "import 'package:flutter/material.dart';\n\nWidget f() => Assets\n".into(),
        };
        let items = plugin.completion(&unimported, Position::new(2, 20), None);
        let assets_item = items.iter().find(|i| i.label == "Assets").expect("Assets item");
        assert_eq!(assets_item.sort_text.as_deref(), Some("0000_Assets"));
        assert_eq!(assets_item.additional_edits.len(), 1);
        assert_eq!(assets_item.additional_edits[0].range.start, Position::new(1, 0));
        assert_eq!(
            assets_item.additional_edits[0].text,
            "import 'package:my_app/gen/assets.gen.dart';\n"
        );
        assert!(!items.iter().any(|i| i.label == "AssetGenImage"));

        let imported = Document {
            path: "/app/lib/home.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "import 'package:flutter/material.dart';\nimport 'package:my_app/gen/assets.gen.dart';\n\nWidget f() => Assets\n".into(),
        };
        let items_after = plugin.completion(&imported, Position::new(3, 20), None);
        assert!(!items_after.iter().any(|i| i.label == "Assets"));

        // Verify collect_import_statements line tracking across block comments + multiple imports
        let multi_comment_src = "\
/*
 * Header license
 * line 3
 */
import 'package:flutter/material.dart';
import 'package:flutter/widgets.dart';

Widget f() => Assets
";
        let comment_items = plugin.completion(
            &Document {
                path: "/app/lib/commented.dart".into(),
                language: "dart".into(),
                version: 1,
                text: multi_comment_src.into(),
            },
            Position::new(7, 20),
            None,
        );
        let comment_assets = comment_items.iter().find(|i| i.label == "Assets").unwrap();
        assert_eq!(comment_assets.additional_edits[0].range.start, Position::new(6, 0));
    }

    #[test]
    fn caches_document_scans_across_flutter_providers_and_invalidates_on_version() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/app"));
        host.add_file(
            "pubspec.yaml",
            "name: my_app\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );
        host.set_setting("closingLabels", "true");

        let mut plugin = FlutterPlugin::default();
        let doc = Document {
            path: "/app/lib/cached_widget.dart".into(),
            language: "dart".into(),
            version: 1,
            text: SAMPLE_WIDGET.into(),
        };
        let lf_doc = LfDoc {
            path: doc.path.clone(),
            language: doc.language.clone(),
            version: doc.version,
            text: doc.text.clone(),
        };
        let inlay_doc = InlayDoc {
            path: doc.path.clone(),
            language: doc.language.clone(),
            version: doc.version,
            text: doc.text.clone(),
        };
        let tok_doc = openidea_plugin::semantic_tokens::Document {
            path: doc.path.clone(),
            language: doc.language.clone(),
            version: doc.version,
            text: doc.text.clone(),
        };

        assert_eq!(plugin.colors(&lf_doc).len(), 1);
        assert!(plugin.hover(&doc, Position::new(10, 10)).is_some());
        assert_eq!(plugin.line_markers(&doc).len(), 1);
        assert!(plugin.diagnostics(&doc).is_empty());
        assert!(!plugin.inlay_hints(&inlay_doc, Range::new(Position::new(0, 0), Position::new(20, 0))).is_empty());
        let actions_a = plugin.code_actions(&doc, Range::new(Position::new(9, 14), Position::new(9, 14)));
        let actions_b = plugin.code_actions(&doc, Range::new(Position::new(7, 14), Position::new(7, 14)));
        assert!(!actions_b.is_empty());
        let pad_action = actions_a.into_iter().find(|a| a.title == "Wrap with Padding").unwrap();
        assert!(plugin.resolve_code_action(&doc, pad_action).is_ok());
        assert!(plugin.code_lenses(&lf_doc).is_empty());
        assert!(plugin.gutter_actions(&lf_doc).is_empty());
        assert!(!plugin.semantic_tokens(&tok_doc).is_empty());

        let (hits, misses) = plugin.doc_cache.stats();
        assert_eq!(misses, 1);
        assert!(hits >= 8, "expected at least 8 cache hits, got {hits}");

        // Version bump invalidates cached scans and returns updated colors
        let v2_lf = LfDoc {
            path: doc.path.clone(),
            language: doc.language.clone(),
            version: 2,
            text: "Container(color: Colors.red, child: const Icon(Icons.home))".into(),
        };
        let colors_v2 = plugin.colors(&v2_lf);
        assert_eq!(colors_v2.len(), 1);
        assert!(colors_v2[0].red > 0.9);
        assert_eq!(plugin.doc_cache.stats().1, 2);
    }
}
