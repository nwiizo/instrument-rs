//! instrument-rs: A Rust CLI tool for detecting optimal instrumentation points
//!
//! This library analyzes Rust codebases to identify critical paths that need
//! observability instrumentation (tracing, logging, metrics). It traces execution
//! flows from HTTP/gRPC endpoints to help teams implement comprehensive
//! observability strategies.
//!
//! # Features
//!
//! - **AST-based Analysis**: Deep code analysis using Rust's syntax tree
//! - **Call Graph Construction**: Build and analyze function call relationships
//! - **Pattern Recognition**: Identify business logic, DB calls, external APIs
//! - **Framework Detection**: Auto-detect web frameworks (axum, actix, rocket, tonic)
//! - **Instrumentation Detection**: Find where `#[instrument]` should be added
//! - **Multiple Output Formats**: Human-readable, JSON, Mermaid diagrams
//!
//! # Quick Start
//!
//! ```no_run
//! use instrument_rs::{Analyzer, Config};
//!
//! let config = Config::default();
//! let analyzer = Analyzer::new(config);
//! let result = analyzer.analyze(&["src"])?;
//!
//! println!("Found {} instrumentation points", result.points.len());
//! # Ok::<(), instrument_rs::Error>(())
//! ```
//!
//! # Architecture
//!
//! The library is organized into these key modules:
//!
//! - [`ast`]: AST parsing and analysis
//! - [`call_graph`]: Function call graph construction
//! - [`patterns`]: Pattern matching for code constructs
//! - [`framework`]: Web framework detection
//! - [`detector`]: Instrumentation point detection
//! - [`output`]: Report generation in various formats

#![warn(missing_docs)]
#![warn(clippy::all)]
// Temporarily relax some clippy lints during refactoring
#![allow(clippy::similar_names)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::ptr_arg)]
#![allow(clippy::collapsible_if)]
#![allow(clippy::collapsible_match)]
#![allow(clippy::collapsible_str_replace)]
#![allow(clippy::redundant_closure)]
#![allow(clippy::should_implement_trait)]
#![allow(clippy::single_char_add_str)]
#![allow(clippy::new_without_default)]
#![allow(noop_method_call)]
#![allow(dead_code)]
#![allow(unused_variables)]

pub mod ast;
pub mod call_graph;
pub mod config;
pub mod dependencies;
#[cfg(test)]
mod dependencies_test;
pub mod detector;
pub mod error;
pub mod fixer;
pub mod framework;
pub mod output;
pub mod patterns;

pub use config::Config;
pub use dependencies::{DetectionContext, ProjectDependencies};
pub use error::{Error, Result};

// Re-export call graph types for convenience
pub use call_graph::{CallGraph, GraphBuilder};

use std::path::{Path, PathBuf};
use walkdir::WalkDir;

/// Analysis result containing all detected information
#[derive(Debug)]
pub struct AnalysisResult {
    /// Detected HTTP/gRPC endpoints
    pub endpoints: Vec<detector::Endpoint>,
    /// Function call graph
    pub call_graph: CallGraph,
    /// Matched patterns (DB calls, external APIs, etc.)
    pub patterns: Vec<patterns::MatchResult>,
    /// Suggested instrumentation points
    pub points: Vec<detector::InstrumentationPoint>,
    /// Existing instrumentation found in code
    pub existing_instrumentation: Vec<detector::ExistingInstrumentation>,
    /// Gaps in instrumentation coverage
    pub gaps: Vec<detector::InstrumentationGap>,
    /// Rule violations found in existing instrumentation
    pub rule_violations: Vec<detector::rules::RuleViolation>,
    /// Project dependencies (for context-aware detection)
    pub dependencies: ProjectDependencies,
    /// Analysis statistics
    pub stats: AnalysisStats,
}

/// Statistics about the analyzed codebase
#[derive(Debug, Default)]
pub struct AnalysisStats {
    /// Total files analyzed
    pub total_files: usize,
    /// Total functions found
    pub total_functions: usize,
    /// Total lines of code
    pub total_lines: usize,
    /// Number of endpoints detected
    pub endpoints_count: usize,
    /// Number of instrumentation points suggested
    pub instrumentation_points: usize,
    /// Number of existing instrumentation found
    pub existing_count: usize,
    /// Number of instrumentation gaps found
    pub gaps_count: usize,
    /// Number of rule violations found
    pub rule_violations_count: usize,
}

/// The main analyzer for detecting instrumentation points
pub struct Analyzer {
    config: Config,
}

impl Analyzer {
    /// Creates a new analyzer with the given configuration
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// Analyze the given paths and return detection results
    ///
    /// # Arguments
    ///
    /// * `paths` - Paths to analyze (files or directories)
    ///
    /// # Errors
    ///
    /// Returns an error if file reading or parsing fails
    pub fn analyze<P: AsRef<Path>>(&self, paths: &[P]) -> Result<AnalysisResult> {
        self.analyze_scoped(paths, None, false)
    }

    /// Restrict every analysis stage, including fix generation, to matching files.
    ///
    /// # Errors
    ///
    /// Returns an error if the filter selects no Rust files or a selected file
    /// cannot be parsed. Use the endpoint flag to restrict call traversal to handlers.
    pub fn analyze_scoped<P: AsRef<Path>>(
        &self,
        paths: &[P],
        filter: Option<&regex::Regex>,
        trace_from_endpoints: bool,
    ) -> Result<AnalysisResult> {
        // 0. Analyze project dependencies for context-aware detection
        let project_root = paths.first().map(|p| p.as_ref()).unwrap_or(Path::new("."));
        let manifest = project_root
            .ancestors()
            .map(|dir| dir.join("Cargo.toml"))
            .find(|path| path.is_file());
        let dependencies = manifest
            .and_then(|path| ProjectDependencies::from_manifest(&path).ok())
            .unwrap_or_default();
        let context = DetectionContext::from_deps(dependencies);

        // 1. Collect all Rust files
        let files = self.collect_files(paths)?;

        // 2. Parse files sequentially (syn types don't implement Send)
        let parsed = files
            .iter()
            .filter(|path| {
                filter
                    .is_none_or(|pattern| path.to_str().is_some_and(|name| pattern.is_match(name)))
            })
            .map(|path| self.parse_file(path))
            .collect::<Result<Vec<_>>>()?;
        if parsed.is_empty() {
            let message = if filter.is_some() {
                "--filter-path matched no Rust files"
            } else {
                "no Rust files found"
            };
            return Err(Error::Generic(message.into()));
        }

        // 3. Build call graph
        let mut graph_builder = GraphBuilder::new();
        for source in &parsed {
            graph_builder.add_parsed_file(source)?;
        }
        for source in &parsed {
            graph_builder.trace_parsed(source);
        }
        let mut call_graph = graph_builder.build()?;

        // 4. Detect framework and endpoints (use deps for framework hint)
        use config::FrameworkType;
        use framework::DetectedFramework;
        let framework = match self.config.framework {
            FrameworkType::Auto => self.detect_framework_with_context(&parsed, &context),
            FrameworkType::Axum => DetectedFramework::Axum,
            FrameworkType::Actix => DetectedFramework::Actix,
            FrameworkType::Rocket => DetectedFramework::Rocket,
            FrameworkType::Tonic => DetectedFramework::Tonic,
        };
        let mut endpoints = self.detect_endpoints(&parsed, &framework);
        let mut roots = Vec::new();
        for endpoint in &mut endpoints {
            let handler = endpoint.handler.trim_start_matches("crate::");
            let mut candidates = call_graph.nodes().filter(|node| {
                node.line().is_some()
                    && if handler.contains("::") {
                        node.id == handler
                    } else {
                        node.name == handler
                            && node.file().as_ref() == Some(&endpoint.location.file)
                    }
            });
            if let Some(node) = candidates.next() {
                if candidates.next().is_none() {
                    endpoint.location.file = node.file().unwrap_or_default();
                    endpoint.location.line = node.line().unwrap_or_default();
                    endpoint.location.function_name.clone_from(&node.id);
                    roots.push(node.id.clone());
                }
            }
        }
        if trace_from_endpoints {
            if roots.is_empty() {
                return Err(Error::Generic(
                    "no endpoint handlers resolved in selected files".into(),
                ));
            }
            call_graph = call_graph.reachable_subgraph(&roots, self.config.max_depth);
        }

        // 5. Match patterns with dependency context
        let patterns = self.match_patterns_with_context(&call_graph, &context);

        // 6. Detect instrumentation points
        let mut points = self.detect_instrumentation_points(&call_graph, &endpoints, &patterns);
        let mut locations = std::collections::HashSet::new();
        points.retain(|point| {
            let loc = &point.location;
            loc.line > 0
                && !loc.file.as_os_str().is_empty()
                && locations.insert((loc.file.clone(), loc.line, loc.function_name.clone()))
        });

        // 7. Detect existing instrumentation
        let existing_instrumentation = detector::existing::detect_existing_instrumentation(&parsed);

        // 8. Detect gaps (instrumentation points without existing instrumentation)
        let gaps = self.detect_gaps(&points, &existing_instrumentation);

        // 9. Check naming convention rules
        let rule_checker = detector::rules::RuleChecker::new(&self.config.naming_rules);
        let mut rule_violations = rule_checker.check_existing(&existing_instrumentation);
        rule_violations.extend(rule_checker.check_points(&points));

        // 10. Compute stats
        let stats = AnalysisStats {
            total_files: parsed.len(),
            total_functions: call_graph
                .nodes()
                .filter(|node| node.line().is_some())
                .count(),
            total_lines: parsed.iter().map(|p| p.line_count()).sum(),
            endpoints_count: endpoints.len(),
            instrumentation_points: points.len(),
            existing_count: existing_instrumentation.len(),
            gaps_count: gaps.len(),
            rule_violations_count: rule_violations.len(),
        };

        // Extract dependencies from context
        let dependencies = context.deps;

        Ok(AnalysisResult {
            endpoints,
            call_graph,
            patterns,
            points,
            existing_instrumentation,
            gaps,
            rule_violations,
            dependencies,
            stats,
        })
    }

    fn collect_files<P: AsRef<Path>>(&self, paths: &[P]) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();

        for path in paths {
            let path = path.as_ref();
            if path.is_symlink() || !path.exists() {
                return Err(Error::Generic(format!(
                    "expected an existing non-symlink path: {}",
                    path.display()
                )));
            }
            if path.is_file() {
                if path.extension().is_some_and(|ext| ext == "rs") {
                    files.push(path.to_path_buf());
                }
            } else if path.is_dir() {
                for entry in WalkDir::new(path).into_iter().filter_entry(|entry| {
                    entry.depth() == 0
                        || !entry.file_type().is_dir()
                        || !self
                            .config
                            .exclude_patterns
                            .iter()
                            .any(|p| entry.file_name() == std::ffi::OsStr::new(p))
                }) {
                    let entry = entry.map_err(|e| Error::Generic(e.to_string()))?;
                    let p = entry.path();
                    if entry.file_type().is_file() && p.extension().is_some_and(|ext| ext == "rs") {
                        files.push(p.to_path_buf());
                    }
                }
            }
        }

        files.sort();
        files.dedup();
        Ok(files)
    }

    fn parse_file(&self, path: &Path) -> Result<ast::SourceFile> {
        ast::SourceFile::parse(path)
    }

    fn detect_framework(&self, parsed: &[ast::SourceFile]) -> framework::DetectedFramework {
        // Check for framework-specific imports
        for file in parsed {
            let source = file.source();
            if source.contains("axum::") || source.contains("use axum") {
                return framework::DetectedFramework::Axum;
            }
            if source.contains("actix_web::") || source.contains("use actix_web") {
                return framework::DetectedFramework::Actix;
            }
            if source.contains("rocket::") || source.contains("#[rocket") {
                return framework::DetectedFramework::Rocket;
            }
            if source.contains("tonic::") || source.contains("use tonic") {
                return framework::DetectedFramework::Tonic;
            }
        }
        framework::DetectedFramework::Unknown
    }

    /// Detect framework using both source analysis and dependency information
    fn detect_framework_with_context(
        &self,
        parsed: &[ast::SourceFile],
        context: &DetectionContext,
    ) -> framework::DetectedFramework {
        // First check dependencies (more reliable)
        if context
            .deps
            .frameworks
            .contains(&dependencies::FrameworkCrate::Axum)
        {
            return framework::DetectedFramework::Axum;
        }
        if context
            .deps
            .frameworks
            .contains(&dependencies::FrameworkCrate::ActixWeb)
        {
            return framework::DetectedFramework::Actix;
        }
        if context
            .deps
            .frameworks
            .contains(&dependencies::FrameworkCrate::Rocket)
        {
            return framework::DetectedFramework::Rocket;
        }
        if context
            .deps
            .frameworks
            .contains(&dependencies::FrameworkCrate::Tonic)
        {
            return framework::DetectedFramework::Tonic;
        }

        // Fall back to source analysis
        self.detect_framework(parsed)
    }

    fn detect_endpoints(
        &self,
        parsed: &[ast::SourceFile],
        framework_type: &framework::DetectedFramework,
    ) -> Vec<detector::Endpoint> {
        detector::endpoint::detect_endpoints(parsed, framework_type)
    }

    fn match_patterns_with_context(
        &self,
        graph: &CallGraph,
        context: &DetectionContext,
    ) -> Vec<patterns::MatchResult> {
        graph
            .nodes()
            .filter_map(|node| {
                let (category, confidence) = classify_operation(&node.id, context)?;
                let mut result = patterns::MatchResult::with_location(
                    node.file().unwrap_or_default(),
                    node.id.clone(),
                    node.line().unwrap_or(0),
                );
                result.category = category;
                result.confidence = confidence;
                Some(result)
            })
            .collect()
    }

    fn detect_instrumentation_points(
        &self,
        graph: &CallGraph,
        endpoints: &[detector::Endpoint],
        patterns: &[patterns::MatchResult],
    ) -> Vec<detector::InstrumentationPoint> {
        detector::priority::prioritize_points(graph, endpoints, patterns, self.config.threshold)
    }

    /// Detect gaps between suggested instrumentation points and existing instrumentation
    fn detect_gaps(
        &self,
        points: &[detector::InstrumentationPoint],
        existing: &[detector::ExistingInstrumentation],
    ) -> Vec<detector::InstrumentationGap> {
        let mut gaps = Vec::new();

        for point in points {
            // Check if this point has existing instrumentation
            let has_existing = existing.iter().any(|e| {
                e.location.file == point.location.file
                    && e.location.line == point.location.line
                    && matches!(
                        e.kind,
                        detector::ExistingKind::TracingInstrument
                            | detector::ExistingKind::ManualSpan
                    )
            });

            if !has_existing {
                let severity = match point.priority {
                    detector::Priority::Critical => detector::GapSeverity::Critical,
                    detector::Priority::High => detector::GapSeverity::Major,
                    _ => detector::GapSeverity::Minor,
                };

                gaps.push(detector::InstrumentationGap {
                    location: point.location.clone(),
                    description: format!(
                        "{} ({}) has no instrumentation",
                        point.location.function_name,
                        point.kind.name()
                    ),
                    suggested_fix: format!(
                        "#[tracing::instrument(name = {:?}, skip_all)]",
                        point.suggested_span_name
                    ),
                    severity,
                });
            }
        }

        gaps
    }
}

/// Prefer dependency-specific matches, then application logic, then
/// broader names only if the corresponding dependency is present.
fn classify_operation(name: &str, context: &DetectionContext) -> Option<(patterns::Category, f64)> {
    use patterns::Category::{BusinessLogic, Cache, Database, ErrorHandling, HttpClient};

    if context.is_likely_db_operation(name) {
        return Some((Database, context.db_priority));
    }
    if context.is_likely_http_call(name) {
        return Some((HttpClient, context.http_priority));
    }
    if context.is_likely_cache_operation(name) {
        return Some((Cache, context.cache_priority));
    }

    let lower = name.to_lowercase();
    let matches_any = |terms: &[&str]| terms.iter().any(|term| lower.contains(term));
    if matches_any(&[
        "error", "map_err", "catch", "recover", "fallback", "retry", "validate",
    ]) {
        return Some((ErrorHandling, 0.8));
    }
    if matches_any(&[
        "process",
        "handle",
        "create",
        "calculate",
        "authorize",
        "authenticate",
        "payment",
        "order",
        "checkout",
        "register",
        "login",
        "logout",
        "subscribe",
        "publish",
    ]) {
        return Some((BusinessLogic, 0.7));
    }
    if context.deps.has_database()
        && matches_any(&[
            "connect", "database", "db_", "_db", "sql", "postgres", "redis", "mongo", "dynamo",
        ])
    {
        return Some((Database, 0.7));
    }
    if context.deps.has_http_client()
        && matches_any(&[
            "request", "response", "http", "fetch", "client", "get_", "post_", "put_", "delete_",
            "patch_", "remote", "external",
        ])
    {
        return Some((HttpClient, 0.6));
    }
    None
}

/// Alias for `Analyzer` for backward compatibility
#[deprecated(since = "0.2.0", note = "Use `Analyzer` instead")]
pub type Instrumentor = Analyzer;

#[cfg(test)]
mod classification_tests {
    use super::*;
    use crate::dependencies::{DatabaseCrate, HttpClientCrate};
    use crate::patterns::Category;

    #[test]
    fn dependencies_and_match_strength_determine_precedence() {
        let mut deps = ProjectDependencies::default();
        let without_clients = DetectionContext::from_deps(ProjectDependencies::default());
        assert_eq!(classify_operation("get_user", &without_clients), None);
        assert_eq!(classify_operation("db_connect", &without_clients), None);
        deps.http_clients.insert(HttpClientCrate::Reqwest);
        deps.databases.insert(DatabaseCrate::Sqlx);
        let context = DetectionContext::from_deps(deps);
        for (name, expected, confidence) in [
            ("fetch_from_client", Category::Database, context.db_priority),
            ("send_request", Category::HttpClient, context.http_priority),
            ("VALIDATE_ORDER", Category::ErrorHandling, 0.8),
            ("get_order", Category::BusinessLogic, 0.7),
            ("db_connect", Category::Database, 0.7),
            ("get_user", Category::HttpClient, 0.6),
        ] {
            assert_eq!(
                classify_operation(name, &context),
                Some((expected, confidence)),
                "{name}"
            );
        }
    }
}
