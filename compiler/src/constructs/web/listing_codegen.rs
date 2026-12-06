//! `impl Gen` for a `listing` whose body returns a query: the sort columns,
//! the count, the paged SQL query and the page response.
//!
//! The body returns a `Query<M>` or a `Mapped<M, F>`. The handler adds the
//! joins the `sort=` and `search=` columns need, counts the rows, orders them (the request's
//! `search` rank first, then `sorts` in request order, then the declared `sort=`; the runtime adds the
//! query's own order and the id tiebreak), pages them, decodes the rows and
//! maps `F` over them.

use crate::constructs::web::ListingSource;
use crate::pipeline::codegen::*;
use crate::pipeline::sema::types::Type;

use super::codegen::LOC;

impl Gen<'_> {
    /// The dotted names (`author.handle`) of the current listing's `sort=`
    /// columns, if it returns a query.
    pub(crate) fn web_sort_names(&self) -> Option<Vec<String>> {
        self.typed.listing_sources.get(&self.func)?;
        let cols = self.typed.listing_sorts.get(&self.func)?;
        Some(
            cols.iter()
                .map(|c| {
                    let mut parts = c.path.clone();
                    parts.push(c.field.clone());
                    parts.join(".")
                })
                .collect(),
        )
    }

    /// The dotted names of the current listing's `search=` columns, if it
    /// returns a query.
    pub(crate) fn web_search_names(&self) -> Option<Vec<String>> {
        self.typed.listing_sources.get(&self.func)?;
        let cols = self.typed.listing_searches.get(&self.func)?;
        Some(
            cols.iter()
                .map(|c| {
                    let mut parts = c.path.clone();
                    parts.push(c.field.clone());
                    parts.join(".")
                })
                .collect(),
        )
    }

    /// The Rust return type of a function: for the body of a query listing,
    /// the query it returns instead of the declared list.
    pub(crate) fn web_body_ret(&self, ret: &Type) -> String {
        let Some(src) = self.typed.listing_sources.get(&self.func) else {
            return rust_type(ret, self.typed);
        };
        let model = self.query_row_type(src.model);
        if src.mapped {
            let item = rust_type(&src.item, self.typed);
            format!(
                "::ouro_rt::orm::Mapped<{model}, dyn Fn({model}) -> ::std::result::Result<{item}, crate::__Raised>>"
            )
        } else {
            format!("::ouro_rt::orm::Query<{model}>")
        }
    }

    /// The rest of the handler of a query listing; `result` is the body's call.
    pub(crate) fn web_listing_query(&mut self, result: &str, source: &ListingSource) {
        let cols = self
            .typed
            .listing_sorts
            .get(&self.func)
            .cloned()
            .unwrap_or_default();
        let searches = self
            .typed
            .listing_searches
            .get(&self.func)
            .cloned()
            .unwrap_or_default();
        let refs: Vec<&_> = cols.iter().chain(searches.iter()).collect();
        let joins = self.column_joins(&refs);
        let frags: Vec<String> = cols.iter().map(|c| self.query_column(c)).collect();
        self.line(&format!(
            "let __cols: ::std::vec::Vec<::ouro_rt::orm::Frag> = ::std::vec![{}];",
            frags.join(", ")
        ));
        let declared: Vec<String> = cols
            .iter()
            .enumerate()
            .map(|(i, c)| {
                format!(
                    "::ouro_rt::orm::Frag::order_term(__cols[{i}].clone(), {})",
                    c.desc
                )
            })
            .collect();
        self.line("let mut __first: ::std::vec::Vec<::ouro_rt::orm::Frag> = __sorts.iter().map(|(__i, __d)| ::ouro_rt::orm::Frag::order_term(__cols[*__i].clone(), *__d)).collect();");
        self.line(&format!(
            "__first.extend(::std::vec![{}]);",
            declared.join(", ")
        ));
        let search_frags: Vec<String> = searches.iter().map(|c| self.query_column(c)).collect();
        self.line(&format!("let __qr = {result};"));
        let (q, map) = if source.mapped {
            ("__qr.query", true)
        } else {
            ("__qr", false)
        };
        self.line(&format!("let __q = ({q}){joins};"));
        if !searches.is_empty() {
            self.line(&format!(
                "let (__q, __rank) = match &__search {{ ::std::option::Option::Some(__t) => {{ let (__q, __r) = __q.search(&[{}], __t); (__q, ::std::option::Option::Some(__r)) }} ::std::option::Option::None => (__q, ::std::option::Option::None) }};",
                search_frags.join(", ")
            ));
            self.line("let __first: ::std::vec::Vec<::ouro_rt::orm::Frag> = __rank.into_iter().chain(__first).collect();");
        }
        self.line(&format!("let __total = __q.total({LOC});"));
        self.line("let __q = __q.listing_order(__first).page(__limit, __offset);");
        let dec = self.orm_decoder_path(source.model);
        self.line(&format!("let __rows = __q.all({dec}, {LOC});"));
        self.line("let __more = __offset + (__rows.len() as i64) < __total;");
        if map {
            self.line("let mut __page = ::std::vec::Vec::new();");
            self.line("for __r in __rows { match (*__qr.f.0)(__r) { ::std::result::Result::Ok(__v) => __page.push(__v), ::std::result::Result::Err(__e) => return crate::__web::raised(&__e, __camel) } }");
        } else {
            self.line("let __page = __rows;");
        }
        self.web_page_response(
            &source.item,
            "::ouro_rt::List::from_vec(__page)",
            "__total",
            "__more",
        );
    }

    /// Encode the `Page` of a listing and make it the response.
    pub(crate) fn web_page_response(&mut self, item: &Type, items: &str, total: &str, more: &str) {
        let page = self.web_type("Page");
        let build = self.build(
            page,
            &[
                format!("v_items: {items}"),
                format!("v_total: {total}"),
                "v_limit: __limit".to_string(),
                "v_offset: __offset".to_string(),
                format!("v_has_more: {more}"),
            ],
            std::slice::from_ref(item),
        );
        let t = Type::Named(page, "Page".into(), vec![item.clone()]);
        let out = self.web_encode(&t, &build, "200");
        self.line(&out);
    }
}
