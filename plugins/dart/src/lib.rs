//! `xirf.dart` — OpenIDEA plugin porting Dart IntelliJ support.

mod commands;
mod editor;
mod execution;
mod highlighting;
mod mcp;
mod views;

use dart_core::DocCache;
use dart_core::cli::OutdatedPackage;
use dart_core::dart_syntax::{
    DartFold, DartToken, DirectiveLink, RunnableEntry, dart_overlay_semantic_tokens,
    find_directives, find_fold_ranges, find_runnables, pubspec_semantic_tokens,
};
use dart_core::pubspec::Pubspec;
use dart_core::test_json::TestJsonParser;
use openidea_plugin::{
    ConsoleRule, Context, Error, Event, EventKind, Invocation, Plugin, host, register_plugin,
};
use std::collections::HashMap;

#[derive(Default)]
pub struct DartDocScan {
    pub runnables: Option<Vec<RunnableEntry>>,
    pub directives: Option<Vec<DirectiveLink>>,
    pub folds: Option<Vec<DartFold>>,
    pub pubspec: Option<Pubspec>,
    pub dart_tokens: Option<(bool, Vec<DartToken>)>,
    pub pubspec_tokens: Option<Vec<DartToken>>,
}

#[derive(Default)]
pub struct DartPlugin {
    pub outdated: HashMap<String, OutdatedPackage>,
    pub test_parser: TestJsonParser,
    pub last_test_config: Option<String>,
    pub test_prefix: Vec<String>,
    pub pubspec_cache: HashMap<String, Option<Pubspec>>,
    pub doc_cache: DocCache<DartDocScan>,
}

impl DartPlugin {
    pub fn invalidate_project_caches(&mut self) {
        self.pubspec_cache.clear();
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

    pub fn cached_runnables(&mut self, path: &str, version: u64, text: &str) -> &[RunnableEntry] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.runnables.get_or_insert_with(|| find_runnables(text))
    }

    pub fn cached_directives(&mut self, path: &str, version: u64, text: &str) -> &[DirectiveLink] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.directives.get_or_insert_with(|| find_directives(text))
    }

    pub fn cached_folds(&mut self, path: &str, version: u64, text: &str) -> &[DartFold] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.folds.get_or_insert_with(|| find_fold_ranges(text))
    }

    pub fn cached_doc_pubspec(&mut self, path: &str, version: u64, text: &str) -> &Pubspec {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry.pubspec.get_or_insert_with(|| Pubspec::parse(text))
    }

    pub fn cached_dart_tokens(
        &mut self,
        path: &str,
        version: u64,
        text: &str,
        highlight_calls: bool,
    ) -> &[DartToken] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        let needs_compute = match &entry.dart_tokens {
            Some((cached_calls, _)) => *cached_calls != highlight_calls,
            None => true,
        };
        if needs_compute {
            entry.dart_tokens = Some((
                highlight_calls,
                dart_overlay_semantic_tokens(text, highlight_calls),
            ));
        }
        &entry.dart_tokens.as_ref().expect("populated").1
    }

    pub fn cached_pubspec_tokens(&mut self, path: &str, version: u64, text: &str) -> &[DartToken] {
        let entry = self.doc_cache.get_or_insert(path, version, text);
        entry
            .pubspec_tokens
            .get_or_insert_with(|| pubspec_semantic_tokens(text))
    }
}

impl Plugin for DartPlugin {
    fn activate(&mut self, _ctx: &Context) -> Result<(), Error> {
        let _ = host::subscribe(EventKind::FileSaved);
        let _ = host::set_console_rules(&[
            ConsoleRule::new(r"^(\s*Error:|Unhandled exception:)")
                .foreground("red")
                .style("bold"),
            ConsoleRule::new(r"^(\s*Warning:|INFO \|)")
                .foreground("yellow"),
            ConsoleRule::new(r"package:[^:\s)]+\.dart:\d+:\d+")
                .foreground("cyan")
                .style("underline"),
            ConsoleRule::new(r"^(\+?\d+\s*:.*All tests passed!|\s*✓)")
                .foreground("green")
                .style("bold"),
            ConsoleRule::new(r"(Some tests failed\.|\bFAILED\b)")
                .foreground("red")
                .style("bold"),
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
                let res = commands::run_pub_command(self, ctx, "get");
                self.invalidate_project_caches();
                res
            }
            "pub-upgrade" => {
                let res = commands::run_pub_command(self, ctx, "upgrade");
                self.invalidate_project_caches();
                res
            }
            "pub-outdated" => commands::run_pub_outdated(self, ctx),
            "pub-deps" => commands::run_pub_command(self, ctx, "deps"),
            "pub-add" => {
                let res = commands::run_pub_add(ctx);
                self.invalidate_project_caches();
                res
            }
            "pub-remove" => {
                let res = commands::run_pub_remove(ctx);
                self.invalidate_project_caches();
                res
            }
            "dart-analyze" => commands::run_dart_analyze(ctx),
            "dart-format" => commands::run_dart_format(ctx),
            "dart-fix" => commands::run_dart_fix(ctx),
            "dart-run" => commands::run_dart_file(ctx),
            "dart-test" => commands::run_dart_test(ctx, arg),
            "run-target" => commands::run_target(ctx, arg),
            "open-pubspec" => commands::open_pubspec(ctx),
            "sort-pubspec" => commands::sort_pubspec(ctx),
            "create-test-file" => commands::create_test_file(ctx),
            "organize-imports" => commands::organize_imports(ctx),
            "toggle-test-file" => commands::toggle_test_file(ctx),
            _ => Err(Error::NotFound(format!("unknown Dart command {id}"))),
        }
    }

    fn handle_events(&mut self, events: &[Event], ctx: &Invocation) {
        for ev in events {
            if let Event::FileSaved(path) = ev {
                if path.ends_with("pubspec.yaml") {
                    self.invalidate_project_caches();
                    host::refresh_view(views::PUB_PACKAGES_VIEW);
                } else if path.ends_with(".dart")
                    && highlighting::setting_bool("formatOnSave", false)
                    && ctx.editor().is_some_and(|e| e.path() == *path)
                {
                    let _ = commands::run_dart_format(ctx);
                }
            }
        }
    }
}

register_plugin!(
    DartPlugin,
    providers,
    semantic_tokens,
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
    use openidea_plugin::language_features::{Document as LfDoc, LanguageFeatures};
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::providers::{Document, Providers};
    use openidea_plugin::semantic_tokens::SemanticTokens;
    use openidea_plugin::views::{ViewEvent, Views};
    use openidea_plugin::{LaunchConfigurations, McpProvider, PluginTestEvent, Position, Range, TestResults};

    #[test]
    fn activates_with_console_rules_and_pubspec_refresh() {
        let host = MockHost::install().with_capabilities(&["events", "project.read"]);
        let mut plugin = DartPlugin::default();
        plugin.activate(&Context::default()).unwrap();
        assert!(host.subscriptions().contains(&EventKind::FileSaved));
        assert_eq!(host.console_rules().len(), 5);

        plugin.handle_events(&[Event::FileSaved("/proj/pubspec.yaml".into())], &host.invocation());
        assert!(host.refreshed_views().contains(&views::PUB_PACKAGES_VIEW.to_owned()));
    }

    #[test]
    fn highlights_dart_and_pubspec_and_validates_pubspec() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/proj"));
        host.add_file("/proj/pubspec.yaml", "name: BadPkg\ndependencies:\n  zeta: ^1.0.0\n  alpha: ^1.0.0\n");
        let mut plugin = DartPlugin::default();

        let dart_tokens = plugin.semantic_tokens(&openidea_plugin::semantic_tokens::Document {
            path: "/proj/lib/main.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "\
AppSourceAGIChat appSourceAGIChatFromMap(Map<String, dynamic> json) {
  if (a < b && c > (d)) return AppSourceAGIChat();
  readBool(data: json['enabled']);
  readList<String>(data: json['allowedAccesses']);
  readMap<String, AppSourceAGIChatSuggestion>(data: json['onboarding']);
  IcaModelOption.fromJson(json: json);
}"
            .into(),
        });
        assert!(dart_tokens.iter().any(|t| {
            t.kind == openidea_plugin::semantic_tokens::TokenKind::Type
                && t.modifiers
                    .contains(&openidea_plugin::semantic_tokens::TokenModifier::DefaultLibrary)
        }));
        assert_eq!(
            dart_tokens
                .iter()
                .filter(|t| matches!(
                    t.kind,
                    openidea_plugin::semantic_tokens::TokenKind::Function
                        | openidea_plugin::semantic_tokens::TokenKind::Method
                ))
                .count(),
            5
        );

        let doc = Document {
            path: "/proj/pubspec.yaml".into(),
            language: "yaml".into(),
            version: 1,
            text: "name: BadPkg\ndependencies:\n  zeta: ^1.0.0\n  alpha: ^1.0.0\n".into(),
        };
        let diags = plugin.diagnostics(&doc);
        assert!(diags.iter().any(|d| d.code.as_deref() == Some("invalid_package_name")));

        let actions = plugin.code_actions(&doc, Range::default());
        assert_eq!(actions.len(), 1);
        assert!(actions[0].edits[0].1[0].text.find("alpha").unwrap() < actions[0].edits[0].1[0].text.find("zeta").unwrap());
    }

    #[test]
    fn renders_pub_packages_view_and_launches_tests() {
        let host = MockHost::install().with_capabilities(&["project.read", "process:dart"]);
        host.set_project_root(Some("/proj"));
        host.add_file(
            "pubspec.yaml",
            "name: demo\nenvironment:\n  sdk: ^3.5.0\ndependencies:\n  http: ^1.2.0\ndev_dependencies:\n  build_runner: ^2.4.0\n",
        );
        host.add_file("lib/main.dart", "void main() {}\n");

        let mut plugin = DartPlugin::default();
        let view = plugin.render(views::PUB_PACKAGES_VIEW, None, &host.invocation()).unwrap();
        assert!(!view.toolbar.is_empty());
        assert!(view.status.unwrap().contains("demo"));

        let configs = plugin.launch_configurations("/proj");
        assert!(configs.iter().any(|c| c.config.id == "dart-test"));
        assert!(configs.iter().any(|c| c.config.id == "build-runner-watch"));

        let evs = plugin.parse(
            "dart-test",
            "{\"type\":\"testStart\",\"test\":{\"id\":1,\"name\":\"adds\"}}\n{\"type\":\"testDone\",\"testID\":1,\"result\":\"success\",\"hidden\":false}\n",
        );
        assert!(matches!(&evs[..], [PluginTestEvent::TestStarted(_), PluginTestEvent::Passed(_)]));

        let lenses = plugin.code_lenses(&LfDoc {
            path: "/proj/lib/main.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "void main() {}".into(),
        });
        assert_eq!(lenses[0].command, "run-target");

        plugin
            .handle(views::PUB_PACKAGES_VIEW, ViewEvent::Activate("dep:4:http".into()), &host.invocation())
            .unwrap();
    }

    #[test]
    fn validates_manifest_and_json_assets() {
        let manifest = include_str!("../plugin.toml");
        assert!(manifest.contains("id = \"xirf.dart\""));
        assert!(manifest.contains("[[extension-points]]"));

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
            assert!(!b.contains("\"completion\""));
            assert!(!b.contains("\"hover\""));
            assert!(!b.contains("\"diagnostics\""));
        }
        assert!(yaml_blocks.iter().any(|b| {
            b.contains("\"completion\"") && b.contains("\"hover\"") && b.contains("\"diagnostics\"")
        }));
        for b in &yaml_blocks {
            assert!(!b.contains("\"line-markers\""));
            assert!(!b.contains("\"folding\""));
            assert!(!b.contains("\"gutter-actions\""));
        }

        for raw in [
            include_str!("../settings/sdk.schema.json"),
            include_str!("../settings/editor.schema.json"),
            include_str!("../mcp/dart_analyze.schema.json"),
            include_str!("../mcp/pub_outdated.schema.json"),
        ] {
            let v: serde_json::Value = serde_json::from_str(raw).unwrap();
            assert!(v.is_object());
        }
        let snippets: serde_json::Value = serde_json::from_str(include_str!("../snippets/dart.json")).unwrap();
        for (_, entry) in snippets.as_object().unwrap() {
            let obj = entry.as_object().unwrap();
            assert!(obj.contains_key("prefix") && obj.contains_key("body"));
            assert!(obj.keys().all(|k| matches!(k.as_str(), "prefix" | "body" | "description")));
        }

        // Verify McpProvider handles unknown tools cleanly.
        let host = MockHost::install().with_capabilities(&["project.read", "process:dart"]);
        host.set_project_root(Some("/proj"));
        let mut plugin = DartPlugin::default();
        assert!(plugin.call("unknown_tool", "{}", &host.invocation()).is_err());
        let _ = Position::default();
    }

    #[test]
    fn dart_format_formats_live_dirty_buffer_via_stdin_not_disk() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "editor.write",
            "process:dart",
        ]);
        host.set_project_root(Some("/proj"));
        host.add_file("lib/main.dart", "void main() {\n  print('saved');\n}\n");
        host.open_editor(
            "/proj/lib/main.dart",
            "dart",
            "void main(){print('UNSAVED-USER-EDIT');}\n",
            &[(0, 0, 0, 0)],
        );
        host.on_process("dart", |args, stdin| {
            assert!(args.contains(&"format".to_owned()));
            assert!(args.contains(&"--output=show".to_owned()));
            assert!(args.contains(&"--summary=none".to_owned()));
            assert!(args.contains(&"--show=none".to_owned()));
            let stdin_name_pos = args.iter().position(|a| a == "--stdin-name").unwrap();
            assert_eq!(args.get(stdin_name_pos + 1).map(String::as_str), Some("/proj/lib/main.dart"));
            assert_eq!(args.last().map(String::as_str), Some("/proj/lib/main.dart"));
            assert_eq!(args.iter().filter(|a| *a == "/proj/lib/main.dart").count(), 1);
            let source = stdin.expect("dart format must receive live editor buffer via stdin");
            assert!(source.contains("UNSAVED-USER-EDIT"));
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: "void main() {\n  print('UNSAVED-USER-EDIT');\n}\n".into(),
                stderr: String::new(),
            })
        });

        let mut plugin = DartPlugin::default();
        let res = plugin.run_command("dart-format", &host.invocation(), None).unwrap();
        assert_eq!(res, None);
        assert_eq!(host.editor_text(), "void main() {\n  print('UNSAVED-USER-EDIT');\n}\n");
        assert!(!host.editor_text().contains("saved"));
    }

    #[test]
    fn dart_format_respects_document_version_and_capabilities() {
        // 1. Missing editor.write capability preserves dirty buffer.
        let host = MockHost::install().with_capabilities(&["project.read", "editor.read", "process:dart"]);
        host.set_project_root(Some("/proj"));
        host.add_file("lib/main.dart", "void main() {\n  print('saved');\n}\n");
        host.open_editor("/proj/lib/main.dart", "dart", "void main(){print('dirty');}\n", &[(0, 0, 0, 0)]);
        host.on_process("dart", |_, stdin| {
            assert_eq!(stdin, Some("void main(){print('dirty');}\n"));
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: "void main() {\n  print('dirty');\n}\n".into(),
                stderr: String::new(),
            })
        });
        let mut plugin = DartPlugin::default();
        assert!(plugin.run_command("dart-format", &host.invocation(), None).is_err());
        assert_eq!(host.editor_text(), "void main(){print('dirty');}\n");

        // 2. Typing advances document version; formatting formats latest buffer and bumps version.
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "editor.read",
            "editor.write",
            "process:dart",
        ]);
        host.set_project_root(Some("/proj"));
        host.open_editor("/proj/lib/main.dart", "dart", "void main(){", &[(0, 0, 0, 0)]);
        host.type_in_editor("print('v2');}\n");
        assert_eq!(host.editor_version(), 2);
        host.on_process("dart", |_, stdin| {
            assert_eq!(stdin, Some("void main(){print('v2');}\n"));
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: "void main() {\n  print('v2');\n}\n".into(),
                stderr: String::new(),
            })
        });
        plugin.run_command("dart-format", &host.invocation(), None).unwrap();
        assert_eq!(host.editor_text(), "void main() {\n  print('v2');\n}\n");
        assert_eq!(host.editor_version(), 3);

        // Unchanged output is a no-op that does not bump version.
        host.on_process("dart", |_, stdin| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(0),
                stdout: stdin.unwrap().to_owned(),
                stderr: String::new(),
            })
        });
        plugin.run_command("dart-format", &host.invocation(), None).unwrap();
        assert_eq!(host.editor_version(), 3);

        // 3. Formatter error exit preserves dirty buffer.
        host.open_editor("/proj/lib/main.dart", "dart", "void main( {\n", &[(0, 0, 0, 0)]);
        host.on_process("dart", |_, _| {
            Ok(openidea_plugin::ProcessOutput {
                status: Some(65),
                stdout: String::new(),
                stderr: "Could not format".into(),
            })
        });
        assert!(plugin.run_command("dart-format", &host.invocation(), None).is_err());
        assert_eq!(host.editor_text(), "void main( {\n");
    }

    #[test]
    fn avoids_flutter_test_duplication_supports_fvm_workspaces_imports_and_navigation() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "project.write",
            "editor.read",
            "editor.write",
            "process:dart",
            "process:fvm",
        ]);
        host.set_project_root(Some("/proj"));
        host.add_dir(".fvm");
        host.add_file(
            "pubspec.yaml",
            "\
name: flutter_mono
environment:
  sdk: ^3.6.0
workspace:
  - packages/core
dependencies:
  flutter:
    sdk: flutter
",
        );
        host.add_file("packages/core/pubspec.yaml", "name: core\nresolution: workspace\n");
        host.add_file("lib/foo.dart", "class Foo {}\n");

        let mut plugin = DartPlugin::default();

        // FVM prefix preserved in select_tests
        let configs = plugin.launch_configurations("/proj");
        assert!(configs.iter().any(|c| c.config.id == "dart-test" && c.config.program == "fvm"));
        assert_eq!(
            plugin.select_tests("dart-test", &[vec!["test/foo_test.dart".into(), "works".into()]]).unwrap(),
            vec!["dart", "test", "--reporter=json", "--plain-name", "works"]
        );

        // No duplicate test lenses or gutter icons in a Flutter project
        let test_doc = LfDoc {
            path: "/proj/test/foo_test.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "void main() {\n  test('a', () {});\n  testWidgets('b', (t) async {});\n}\n".into(),
        };
        assert_eq!(plugin.code_lenses(&test_doc).len(), 1);
        assert_eq!(plugin.code_lenses(&test_doc)[0].command, "run-target");
        assert_eq!(plugin.gutter_actions(&test_doc).len(), 1);

        // Pub Workspace tree section & pubspec links
        let view = plugin.render(views::PUB_PACKAGES_VIEW, None, &host.invocation()).unwrap();
        assert!(format!("{view:?}").contains("Workspace Packages"));
        let links = plugin.document_links(&LfDoc {
            path: "/proj/pubspec.yaml".into(),
            language: "yaml".into(),
            version: 1,
            text: "name: flutter_mono\nworkspace:\n  - packages/core\n".into(),
        });
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "/proj/packages/core/pubspec.yaml");

        // Organize imports command & code actions (organize imports + arrow toggle)
        let dirty = "\
import 'b.dart';
import 'dart:math';

int add(int a, int b) {
  return a + b;
}
";
        host.open_editor("/proj/lib/foo.dart", "dart", dirty, &[(4, 4, 4, 4)]);
        plugin.run_command("organize-imports", &host.invocation(), None).unwrap();
        assert!(host.editor_text().starts_with("import 'dart:math';\n\nimport 'b.dart';"));

        let dart_doc = Document {
            path: "/proj/lib/foo.dart".into(),
            language: "dart".into(),
            version: 1,
            text: dirty.into(),
        };
        let top_actions = plugin.code_actions(&dart_doc, Range::new(Position::new(0, 0), Position::new(0, 0)));
        assert!(top_actions.iter().any(|a| a.title == "Organize Dart imports"));
        let body_actions = plugin.code_actions(&dart_doc, Range::new(Position::new(4, 2), Position::new(4, 2)));
        assert!(body_actions.iter().any(|a| a.title == "Convert to expression body"));

        // Bidirectional test/source navigation
        host.open_editor("/proj/lib/foo.dart", "dart", "class Foo {}\n", &[(0, 0, 0, 0)]);
        plugin.run_command("toggle-test-file", &host.invocation(), None).unwrap();
        assert_eq!(
            openidea_plugin::host::open_editors().unwrap()[0].path,
            "/proj/test/foo_test.dart"
        );
        host.open_editor("/proj/test/foo_test.dart", "dart", "void main() {}\n", &[(0, 0, 0, 0)]);
        plugin.run_command("toggle-test-file", &host.invocation(), None).unwrap();
        assert_eq!(
            openidea_plugin::host::open_editors().unwrap()[0].path,
            "/proj/lib/foo.dart"
        );
    }

    #[test]
    fn caches_pubspec_metadata_until_file_saved() {
        let host = MockHost::install().with_capabilities(&["project.read", "events"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pubspec.yaml", "name: pure_dart\n");

        let mut plugin = DartPlugin::default();
        let test_doc = LfDoc {
            path: "/proj/test/a_test.dart".into(),
            language: "dart".into(),
            version: 1,
            text: "void main() {\n  test('a', () {});\n}\n".into(),
        };
        assert_eq!(plugin.code_lenses(&test_doc).len(), 2);

        host.add_file(
            "pubspec.yaml",
            "name: pure_dart\ndependencies:\n  flutter:\n    sdk: flutter\n",
        );
        assert_eq!(plugin.code_lenses(&test_doc).len(), 2);

        plugin.handle_events(&[Event::FileSaved("/proj/pubspec.yaml".into())], &host.invocation());
        assert_eq!(plugin.code_lenses(&test_doc).len(), 1);
    }

    #[test]
    fn caches_document_scans_per_path_and_version() {
        let host = MockHost::install().with_capabilities(&["project.read"]);
        host.set_project_root(Some("/proj"));
        host.add_file("pubspec.yaml", "name: pure_dart\n");
        host.add_file("test/helper.dart", "int add(int a, int b) => a + b;\n");

        let src = "\
import 'helper.dart';

void main() {
  test('a', () {});
}
";
        let mut plugin = DartPlugin::default();
        let doc = Document {
            path: "/proj/test/cache_test.dart".into(),
            language: "dart".into(),
            version: 1,
            text: src.into(),
        };
        let lf_doc = LfDoc {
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

        assert_eq!(plugin.line_markers(&doc).len(), 2);
        assert_eq!(plugin.code_lenses(&lf_doc).len(), 2);
        assert_eq!(plugin.gutter_actions(&lf_doc).len(), 2);
        assert_eq!(plugin.document_links(&lf_doc).len(), 1);
        assert!(plugin.folding(&lf_doc).is_empty());
        assert!(!plugin.semantic_tokens(&tok_doc).is_empty());
        assert_eq!(plugin.doc_cache.stats(), (5, 1));

        // Bumping version triggers a miss and reflects updated content
        let v2_text = "\
import 'util.dart';

void main() {
  test('a', () {});
  test('b', () {});
}
";
        let lf_v2 = LfDoc {
            path: doc.path.clone(),
            language: doc.language.clone(),
            version: 2,
            text: v2_text.into(),
        };
        assert_eq!(plugin.code_lenses(&lf_v2).len(), 3);
        assert_eq!(plugin.doc_cache.stats(), (5, 2));
    }

    #[test]
    fn code_actions_preserves_anonymous_functions_and_handles_declarations() {
        let host = MockHost::install().with_capabilities(&["editor.read", "editor.write"]);
        let mut plugin = DartPlugin::default();

        let mut apply_convert_action = |src: &str, line: u32, expected_title: &str| -> String {
            let path = "/proj/lib/sample.dart";
            host.open_editor(path, "dart", src, &[(line, 4, line, 4)]);
            let doc = Document {
                path: path.into(),
                language: "dart".into(),
                version: 1,
                text: src.into(),
            };
            let actions = plugin.code_actions(
                &doc,
                Range::new(Position::new(line, 4), Position::new(line, 4)),
            );
            let action = actions
                .iter()
                .find(|a| a.title == expected_title)
                .unwrap_or_else(|| panic!("missing action '{expected_title}' on line {line}"));
            let (_, edits) = action
                .edits
                .iter()
                .find(|(p, _)| p == path)
                .expect("expected edit for document path");
            host.invocation()
                .editor()
                .unwrap()
                .apply_edits(doc.version, edits)
                .unwrap();
            host.editor_text()
        };

        // Callback-in-argument regression (PR #435)
        let callback_src = "\
List<int> twice(List<int> xs) {
  return xs.map((n) {
    return n * 2;
  }).toList();
}
";
        assert_eq!(
            apply_convert_action(callback_src, 2, "Convert to expression body"),
            "\
List<int> twice(List<int> xs) {
  return xs.map((n) => n * 2).toList();
}
"
        );

        // Named function declaration control
        let named_fn_src = "\
int add(int a, int b) {
  return a + b;
}
";
        assert_eq!(
            apply_convert_action(named_fn_src, 1, "Convert to expression body"),
            "int add(int a, int b) => a + b;\n"
        );

        // Getter declaration control
        let getter_src = "\
class Foo {
  int get value {
    return 42;
  }
}
";
        assert_eq!(
            apply_convert_action(getter_src, 2, "Convert to expression body"),
            "\
class Foo {
  int get value => 42;
}
"
        );
    }
}
