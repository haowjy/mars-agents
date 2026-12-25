mod common;

use std::fs;

use mars_schema::ignore::{IgnoreFile, match_ignored};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    ignore_files: Vec<IgnoreFile>,
    paths: Vec<String>,
    scope_root: Option<String>,
}

#[test]
fn ignore_fixtures_match_expected() {
    let cases = common::cases("ignore");
    assert!(!cases.is_empty(), "expected at least one ignore fixture");
    for case in cases {
        let req: Request =
            serde_json::from_str(&fs::read_to_string(case.join("request.json")).unwrap()).unwrap();
        let actual = match_ignored(&req.ignore_files, &req.paths, req.scope_root.as_deref());
        common::assert_file(&case.join("expected.json"), &common::pretty(&actual));
    }
}
