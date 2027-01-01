//! Local retrieval from the verified bundled examples, never filesystem search.
use super::{GarmentTemplate, Value, cm, json};
use crate::template_catalog::{ENTRIES, Selection};
use std::collections::BTreeSet;

pub fn library_features() -> &'static [&'static str] {
    &[
        "curved",
        "chain",
        "partial",
        "ease",
        "notches",
        "zipper",
        "armhole",
        "sleeve",
        "shoulder",
        "cuff",
        "neck",
        "rectangle",
    ]
}

fn features(t: &GarmentTemplate) -> BTreeSet<&'static str> {
    let mut keys = BTreeSet::new();
    for p in &t.panels {
        if let Some(poly) = &p.polygon {
            if !poly.curves.is_empty() {
                keys.insert("curved");
            }
            if poly.notches.values().any(|v| !v.is_empty()) {
                keys.insert("notches");
            }
            for k in ["armhole", "sleeve", "shoulder", "cuff", "neck"] {
                if poly.edges.iter().any(|e| e.split('-').next() == Some(k)) {
                    keys.insert(k);
                }
            }
        } else {
            keys.insert("rectangle");
        }
    }
    for s in &t.seams {
        if !s.a_tail.is_empty() || !s.b_tail.is_empty() {
            keys.insert("chain");
        }
        if s.references().any(|r| r.range != [0., 1.]) {
            keys.insert("partial");
        }
        if s.allow_ease {
            keys.insert("ease");
        }
        if !s.notches.is_empty() {
            keys.insert("notches");
        }
        if t.seam_zippers.contains_key(&s.id) {
            keys.insert("zipper");
        }
    }
    keys
}

fn terms(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .replace("t-shirt", "tshirt")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| s.len() > 1)
        .map(|s| {
            match s {
                "robe" => "dress",
                "manche" | "manches" | "sleeves" => "sleeve",
                "épaule" | "épaules" | "shoulders" => "shoulder",
                "emmanchure" | "emmanchures" => "armhole",
                "col" | "encolure" => "neck",
                "courbe" | "courbes" => "curved",
                "crans" => "notches",
                "embu" | "easing" => "ease",
                "chaîne" | "chained" => "chain",
                "partielle" => "partial",
                "poignet" => "cuff",
                "zip" => "zipper",
                other => other,
            }
            .to_owned()
        })
        .collect()
}

#[derive(serde::Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
struct Search {
    query: String,
    require: Vec<String>,
}

pub fn search_pattern_library(args: &Value) -> Result<Value, String> {
    let Search { query, require } =
        serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
    if query.chars().count() > 160
        || require.len() > 12
        || require
            .iter()
            .any(|s| !library_features().contains(&s.as_str()))
    {
        return Err("Use a short query and listed construction features".into());
    }
    let words = terms(&query);
    if !query.trim().is_empty() && words.is_empty() {
        return Err("Enter a garment or construction term".into());
    }
    let mut hits = vec![];
    for e in ENTRIES {
        let selection = Selection::bundled(e.id)?;
        let keys = features(selection.template());
        if !require.iter().all(|k| keys.contains(k.as_str())) {
            continue;
        }
        let text = terms(&format!("{} {} {}", e.id, e.title, e.description));
        let mut matched = vec![];
        let mut missing = vec![];
        let mut rank = 0;
        for word in &words {
            if keys.contains(word.as_str()) {
                rank += 4;
            } else if text.contains(word) {
                rank += 1;
            } else {
                missing.push(word);
                continue;
            }
            matched.push(word);
        }
        if rank == 0 && !words.is_empty() {
            continue;
        }
        hits.push((rank,json!({"template_id":e.id,"title":e.title,"description":e.description,"source":e.source,"license":e.license,"features":keys,"matched":matched,"unmatched":missing,"panels":selection.panel_count,"seams":selection.seam_count})));
    }
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    Ok(
        json!({"applied":false,"results":hits.into_iter().map(|(_,v)|v).collect::<Vec<_>>(),"basis":"Bundled engineering examples only. Feature filters use authored seams and edge names. Text matches may be partial; ease is permission, not intent. No fit or manufacturing claim."}),
    )
}

pub fn inspect_construction(current: &GarmentTemplate, args: &Value) -> Result<Value, String> {
    let fields = args.as_object().ok_or("Expected an object")?;
    if fields.keys().any(|k| k != "template_id") {
        return Err("Only template_id is supported".into());
    }
    let selected;
    let (t, source) = if let Some(id) = fields.get("template_id") {
        selected = Selection::bundled(id.as_str().ok_or("Expected a bundled template id")?)?;
        (
            selected.template(),
            json!({"template_id":id,"source":selected.source,"license":selected.license,"warnings":selected.warnings}),
        )
    } else {
        (current, json!({"source":"current_project"}))
    };
    // Do not truncate identities or assume inactive references were validated by compilation.
    let long = |s: &String| s.len() > 128;
    if t.panels.iter().any(|p| {
        long(&p.id)
            || long(&p.fabric)
            || p.polygon
                .as_ref()
                .is_some_and(|poly| poly.edges.iter().any(long))
    }) || t.seams.iter().any(|s| {
        long(&s.id)
            || s.references()
                .any(|r| long(&r.panel) || r.edge.as_ref().is_some_and(long))
    }) {
        return Err("Construction identifiers exceed the 128-byte inspection limit".into());
    }
    let panels:Vec<_>=t.panels.iter().take(32).map(|p|json!({
        "id":p.id,"declared_cm":[cm(p.pattern.width),cm(p.pattern.height)],
        "fabric":p.fabric,"grain_degrees":p.grain_degrees,
        "edges":p.polygon.as_ref().map(|poly|poly.edges.iter().take(24).collect::<Vec<_>>()),
        "edge_count":p.polygon.as_ref().map_or(4,|poly|poly.edges.len())
    })).collect();
    let seams:Vec<_>=t.seams.iter().take(48).map(|s|json!({
        "id":s.id,"a":s.a,"b":s.b,"a_tail":s.a_tail.iter().take(8).collect::<Vec<_>>(),
        "b_tail":s.b_tail.iter().take(8).collect::<Vec<_>>(),"reverse_b":s.reverse_b,
        "ease_allowed":s.allow_ease,"notch_count":s.notches.len(),
        "zipper":t.seam_zippers.contains_key(&s.id),"explicitly_inactive":t.inactive_seams.contains(&s.id)
    })).collect();
    let truncated = t.panels.len() > 32
        || t.seams.len() > 48
        || t.panels
            .iter()
            .any(|p| p.polygon.as_ref().is_some_and(|p| p.edges.len() > 24))
        || t.seams
            .iter()
            .any(|s| s.a_tail.len() > 8 || s.b_tail.len() > 8);
    let result = json!({"applied":false,"provenance":source,"features":features(t),"panels":panels,"seams":seams,"truncated":truncated,"basis":"Authored base geometry including inactive joins, not simulated closure or active graded size. Null edges denote rectangle sides. Named-edge features are hints only."});
    if result.to_string().len() > 65536 {
        return Err("Construction report exceeds 64 KiB; inspect individual pieces instead".into());
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_inactive_references_before_serialization() {
        let mut t = GarmentTemplate::two_panel_demo();
        t.inactive_seams.insert(t.seams[0].id.clone());
        let mut tail = t.seams[0].a.clone();
        tail.edge = Some("x".repeat(129));
        t.seams[0].a_tail.push(tail);
        assert!(
            inspect_construction(&t, &json!({}))
                .unwrap_err()
                .contains("128-byte")
        );
    }
}
