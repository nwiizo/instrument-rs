//! Axum web framework detector and analyzer
//!
//! This module implements the `FrameworkDetector` trait for the Axum web framework,
//! providing functionality to detect Axum usage and extract HTTP endpoint information.

use super::{
    Endpoint, FrameworkDetector, HandlerInfo, HandlerParam, HttpMethod, RouteInfo, RouterInfo,
};
use crate::{Error, Result};
use std::fs;
use std::path::Path;
use syn::{
    Attribute, Expr, ExprMethodCall, Item, ItemFn, Lit, Meta, Pat, ReturnType, Signature,
    visit::Visit,
};

/// Detector for the Axum web framework
pub struct AxumDetector {
    /// Known Axum extractor types
    extractors: Vec<String>,
}

impl AxumDetector {
    /// Create a new Axum detector
    pub fn new() -> Self {
        Self {
            extractors: vec![
                "Json".to_string(),
                "Path".to_string(),
                "Query".to_string(),
                "Header".to_string(),
                "Extension".to_string(),
                "Form".to_string(),
                "Bytes".to_string(),
                "State".to_string(),
                "ConnectInfo".to_string(),
                "Host".to_string(),
                "OriginalUri".to_string(),
                "RawQuery".to_string(),
                "Request".to_string(),
                "TypedHeader".to_string(),
                "WebSocketUpgrade".to_string(),
            ],
        }
    }

    /// Check if a type is an Axum extractor
    pub fn is_extractor(&self, ty: &str) -> bool {
        let outer = ty.split('<').next().unwrap_or(ty);
        let name = outer.rsplit("::").next().unwrap_or(outer).trim();
        self.extractors.iter().any(|extractor| name == extractor)
    }

    /// Extract HTTP method from a method call
    fn extract_method_from_call(&self, method_name: &str) -> Option<HttpMethod> {
        match method_name {
            "get" => Some(HttpMethod::Get),
            "post" => Some(HttpMethod::Post),
            "put" => Some(HttpMethod::Put),
            "delete" => Some(HttpMethod::Delete),
            "patch" => Some(HttpMethod::Patch),
            "head" => Some(HttpMethod::Head),
            "options" => Some(HttpMethod::Options),
            "trace" => Some(HttpMethod::Trace),
            _ => None,
        }
    }

    /// Parse handler parameters from function signature
    fn parse_handler_params(&self, sig: &Signature) -> Vec<HandlerParam> {
        sig.inputs
            .iter()
            .filter_map(|input| {
                let syn::FnArg::Typed(param) = input else {
                    return None;
                };
                let pat = param.pat.as_ref();
                let name = match pat {
                    Pat::Ident(ident) => ident.ident.to_string(),
                    Pat::TupleStruct(tuple) if tuple.elems.len() == 1 => {
                        let inner = &tuple.elems[0];
                        quote::quote!(#inner).to_string()
                    }
                    _ => quote::quote!(#pat).to_string(),
                };
                let ty = param.ty.as_ref();
                let ty = quote::quote!(#ty).to_string();
                Some(HandlerParam {
                    name,
                    is_extractor: self.is_extractor(&ty),
                    ty,
                })
            })
            .collect()
    }

    /// Extract return type as string
    fn extract_return_type(&self, ret: &ReturnType) -> String {
        match ret {
            ReturnType::Default => "()".to_string(),
            ReturnType::Type(_, ty) => quote::quote!(#ty).to_string(),
        }
    }

    /// Extract documentation from attributes
    fn extract_docs(&self, attrs: &[Attribute]) -> Option<String> {
        let mut docs = Vec::new();

        for attr in attrs {
            if attr.path().is_ident("doc") {
                if let Meta::NameValue(meta) = &attr.meta {
                    if let Expr::Lit(expr_lit) = &meta.value {
                        if let Lit::Str(lit_str) = &expr_lit.lit {
                            docs.push(lit_str.value().trim().to_string());
                        }
                    }
                }
            }
        }

        if docs.is_empty() {
            None
        } else {
            Some(docs.join("\n"))
        }
    }
}

impl FrameworkDetector for AxumDetector {
    fn name(&self) -> &'static str {
        "Axum"
    }

    fn detect(&self, project_root: &Path) -> Result<bool> {
        // Check Cargo.toml for axum dependency
        let cargo_toml_path = project_root.join("Cargo.toml");
        if !cargo_toml_path.exists() {
            return Ok(false);
        }

        let cargo_content = fs::read_to_string(&cargo_toml_path).map_err(|e| Error::Io(e))?;

        // Check for axum in dependencies
        let cargo_toml: toml::Value = toml::from_str(&cargo_content).map_err(|e| Error::Toml(e))?;

        if let Some(deps) = cargo_toml.get("dependencies") {
            if deps.get("axum").is_some() {
                return Ok(true);
            }
        }

        if let Some(deps) = cargo_toml.get("dev-dependencies") {
            if deps.get("axum").is_some() {
                return Ok(true);
            }
        }

        Ok(false)
    }

    fn extract_endpoints(&self, syntax_tree: &syn::File) -> Vec<Endpoint> {
        let mut visitor = EndpointVisitor::new(self);
        visitor.visit_file(syntax_tree);
        visitor.endpoints
    }

    fn analyze_router(&self, item: &Item) -> Option<RouterInfo> {
        let mut visitor = EndpointVisitor::new(self);
        visitor.visit_item(item);
        if !visitor.has_router && visitor.endpoints.is_empty() {
            return None;
        }
        Some(RouterInfo {
            name: match item {
                Item::Fn(function) => function.sig.ident.to_string(),
                _ => "router".into(),
            },
            base_path: None,
            routes: visitor
                .endpoints
                .into_iter()
                .map(|endpoint| RouteInfo {
                    method: endpoint.method,
                    path: endpoint.path,
                    handler: endpoint.handler,
                    middleware: endpoint.middleware,
                })
                .collect(),
            middleware: visitor.layers,
            nested_routers: visitor.nests,
        })
    }

    fn detect_handler(&self, function: &ItemFn) -> Option<HandlerInfo> {
        let sig = &function.sig;

        // Check if function signature matches Axum handler pattern
        // Handlers typically return impl IntoResponse or a specific response type
        let return_type = self.extract_return_type(&sig.output);
        let is_handler = return_type.contains("IntoResponse")
            || return_type.contains("Response")
            || return_type.contains("Result")
            || return_type.contains("Json")
            || return_type.contains("Html")
            || return_type.contains("StatusCode")
            || return_type == "String"
            || return_type.ends_with(" str");

        if !is_handler && return_type != "()" {
            return None;
        }

        let params = self.parse_handler_params(sig);
        let extractors: Vec<String> = params
            .iter()
            .filter(|p| p.is_extractor)
            .map(|p| p.ty.clone())
            .collect();

        Some(HandlerInfo {
            name: sig.ident.to_string(),
            is_async: sig.asyncness.is_some(),
            parameters: params,
            return_type,
            extractors,
            documentation: self.extract_docs(&function.attrs),
        })
    }
}

/// Walk router chains from the receiver outward to preserve registration order.
struct EndpointVisitor<'a> {
    detector: &'a AxumDetector,
    endpoints: Vec<Endpoint>,
    current_module: Vec<String>,
    has_router: bool,
    layers: Vec<String>,
    nests: Vec<String>,
}

impl<'a> EndpointVisitor<'a> {
    fn new(detector: &'a AxumDetector) -> Self {
        Self {
            detector,
            endpoints: Vec::new(),
            current_module: Vec::new(),
            has_router: false,
            layers: Vec::new(),
            nests: Vec::new(),
        }
    }

    fn register(&mut self, path: &str, method: &syn::Ident, handler: Option<&Expr>) {
        let Some(method) = self.detector.extract_method_from_call(&method.to_string()) else {
            return;
        };
        let Some(Expr::Path(handler)) = handler else {
            return;
        };
        self.endpoints.push(Endpoint {
            method,
            path: path.to_owned(),
            handler: handler
                .path
                .segments
                .iter()
                .map(|s| s.ident.to_string())
                .collect::<Vec<_>>()
                .join("::"),
            module_path: self.current_module.clone(),
            line: handler.path.segments[0].ident.span().start().line,
            middleware: Vec::new(),
            documentation: None,
        });
    }

    fn register_methods(&mut self, path: &str, expr: &Expr) {
        match expr {
            Expr::Call(call) => {
                if let Expr::Path(func) = call.func.as_ref() {
                    if let Some(method) = func.path.segments.last() {
                        self.register(path, &method.ident, call.args.first());
                    }
                }
            }
            Expr::MethodCall(call) => {
                self.register_methods(path, &call.receiver);
                self.register(path, &call.method, call.args.first());
            }
            _ => {}
        }
    }
}

impl Visit<'_> for EndpointVisitor<'_> {
    fn visit_expr_call(&mut self, call: &syn::ExprCall) {
        if let Expr::Path(func) = call.func.as_ref() {
            let mut segments = func.path.segments.iter().rev();
            if segments.next().is_some_and(|s| s.ident == "new")
                && segments.next().is_some_and(|s| s.ident == "Router")
            {
                self.has_router = true;
            }
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &ExprMethodCall) {
        syn::visit::visit_expr_method_call(self, call);
        if call.method == "layer" || call.method == "route_layer" {
            if let Some(layer) = call.args.first() {
                self.layers.push(quote::quote!(#layer).to_string());
            }
            return;
        }
        let Some(Expr::Lit(lit)) = call.args.first() else {
            return;
        };
        let Lit::Str(path) = &lit.lit else {
            return;
        };
        let Some(target) = call.args.get(1) else {
            return;
        };
        if call.method == "route" {
            self.register_methods(&path.value(), target);
        } else if call.method == "nest" {
            self.nests.push(path.value());
        } else {
            self.register(&path.value(), &call.method, Some(target));
        }
    }

    fn visit_item_mod(&mut self, module: &syn::ItemMod) {
        self.current_module.push(module.ident.to_string());
        syn::visit::visit_item_mod(self, module);
        self.current_module.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    #[test]
    fn test_axum_detector_creation() {
        let detector = AxumDetector::new();
        assert_eq!(detector.name(), "Axum");
        assert!(detector.is_extractor("Json<User>"));
        assert!(detector.is_extractor("Path<String>"));
        assert!(!detector.is_extractor("String"));
    }

    #[test]
    fn test_method_extraction() {
        let detector = AxumDetector::new();
        assert_eq!(
            detector.extract_method_from_call("get"),
            Some(HttpMethod::Get)
        );
        assert_eq!(
            detector.extract_method_from_call("post"),
            Some(HttpMethod::Post)
        );
        assert_eq!(detector.extract_method_from_call("unknown"), None);
    }

    #[test]
    fn test_handler_detection() {
        let detector = AxumDetector::new();

        let handler: ItemFn = parse_quote! {
            async fn get_user(Path(id): Path<u32>) -> Json<User> {
                Json(User { id })
            }
        };

        let info = detector.detect_handler(&handler).unwrap();
        assert_eq!(info.name, "get_user");
        assert!(info.is_async);
        assert_eq!(info.parameters.len(), 1);
        assert!(info.return_type.contains("Json"));
    }

    #[test]
    fn test_endpoint_extraction() {
        let detector = AxumDetector::new();

        let syntax_tree: syn::File = parse_quote! {
            use axum::{Router, routing::get};

            async fn hello() -> &'static str {
                "Hello, World!"
            }

            fn app() -> Router {
                Router::new()
                    .route("/", get(hello))
                    .route("/users", post(create_user))
            }
        };

        let endpoints = detector.extract_endpoints(&syntax_tree);
        assert_eq!(endpoints.len(), 2);
        assert_eq!(endpoints[0].path, "/");
        assert_eq!(endpoints[0].method, HttpMethod::Get);
        assert_eq!(endpoints[0].handler, "hello");
    }
}
