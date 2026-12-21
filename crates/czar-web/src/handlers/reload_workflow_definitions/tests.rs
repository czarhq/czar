use super::*;

#[test]
fn resolve_definitions_root_defaults_to_current_dir() {
    let cwd = std::env::current_dir().expect("cwd");
    let resolved = resolve_definitions_root(None).expect("resolve");
    assert_eq!(resolved, cwd.canonicalize().unwrap_or(cwd));
}

#[test]
fn classify_skips_yaml_without_workflow_fields() {
    let yaml = "extract:\n  executor: python\n";
    let classification = classify_workflow_source(yaml).expect("classify");
    assert!(matches!(
        classification,
        WorkflowSourceClassification::Snippet { .. }
    ));
}

#[test]
fn classify_skips_placeholder_schema_templates() {
    let yaml = "name: <workflow_name>\ntasks:\n  <task_name>:\n    executor: python|process\n";
    let classification = classify_workflow_source(yaml).expect("classify");
    assert!(matches!(
        classification,
        WorkflowSourceClassification::Snippet { .. }
    ));
}

#[test]
fn classify_keeps_concrete_workflows() {
    let yaml = "name: demo\ntasks:\n  extract:\n    executor: python\n    module: demo\n";
    let classification = classify_workflow_source(yaml).expect("classify");
    assert!(matches!(
        classification,
        WorkflowSourceClassification::WorkflowDefinition
    ));
}

#[test]
fn collect_workflow_definition_sources_ignores_support_yaml() {
    let root = std::env::temp_dir().join(format!("czar-reload-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("demo")).expect("create demo dir");
    std::fs::create_dir_all(root.join("polyglot/docs")).expect("create docs dir");
    std::fs::create_dir_all(root.join("dbt/profiles")).expect("create profiles dir");
    std::fs::create_dir_all(root.join("workflow-schema-reference")).expect("create schema dir");

    std::fs::write(root.join("demo/workflow.yaml"), "name: demo\ntasks: {}\n")
        .expect("write workflow");
    std::fs::write(
        root.join("polyglot/docs/library-executor.yaml"),
        "name: snippet\n",
    )
    .expect("write docs yaml");
    std::fs::write(root.join("dbt/profiles/profiles.yml"), "default: {}\n")
        .expect("write profiles yaml");
    std::fs::write(
        root.join("workflow-schema-reference/valid-example.yaml"),
        "name: example\ntasks: {}\n",
    )
    .expect("write schema example");
    std::fs::write(root.join("demo/czar.yaml"), "env_file: .env\n").expect("write czar config");

    let collected = collect_workflow_definition_sources(&root).expect("collect");
    let labels = collected
        .iter()
        .map(|path| {
            path.strip_prefix(&root)
                .expect("relative path")
                .to_string_lossy()
                .to_string()
        })
        .collect::<Vec<_>>();

    assert_eq!(labels, vec!["demo/workflow.yaml"]);

    std::fs::remove_dir_all(&root).expect("cleanup");
}
