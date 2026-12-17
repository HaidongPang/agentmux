#!/usr/bin/env sh
set -eu

cd "$(dirname "$0")/.."
mode=${1:-write}
case "$mode" in
    write|--check) ;;
    *) printf 'Usage: %s [--check]\n' "$0" >&2; exit 2 ;;
esac

jar=${OPENAPI_GENERATOR_JAR:?Set OPENAPI_GENERATOR_JAR to the OpenAPI Generator CLI 7.17.0 JAR}
java_command=${JAVA:-java}
actual_version=$("$java_command" -jar "$jar" version)
if [ "$actual_version" != '7.17.0' ]; then
    printf 'Expected OpenAPI Generator 7.17.0, got %s\n' "$actual_version" >&2
    exit 2
fi

scratch=$(mktemp -d "${TMPDIR:-/tmp}/agentmux-sdk.XXXXXXXX")
trap 'rm -rf "$scratch"' EXIT HUP INT TERM
cargo run --quiet --locked -p agentmux-rest --bin export-openapi > "$scratch/management.openapi.json"
if ! "$java_command" -jar "$jar" generate \
    -g rust --library reqwest -t tooling/sdk \
    -i "$scratch/management.openapi.json" -o "$scratch/output" \
    --openapi-normalizer SET_TAGS_FOR_ALL_OPERATIONS=Management \
    --global-property apis,models,supportingFiles=mod.rs,apiDocs=false,modelDocs=false,apiTests=false,modelTests=false \
    --additional-properties packageName=agentmux-sdk,supportAsync=true,hideGenerationTimestamp=true,disallowAdditionalPropertiesIfNotPresent=false \
    > "$scratch/openapi-generator.log" 2>&1; then
    cat "$scratch/openapi-generator.log" >&2
    exit 1
fi

cp "$scratch/output/src/apis/management_api.rs" "$scratch/operations.rs"
rustfmt --edition 2024 "$scratch/operations.rs" "$scratch/output/src/models/mod.rs"

if [ "$mode" = '--check' ]; then
    diff -u crates/sdk/src/operations.rs "$scratch/operations.rs"
    diff -ru crates/sdk/src/models "$scratch/output/src/models"
else
    cp "$scratch/management.openapi.json" docs/management.openapi.json
    cp "$scratch/operations.rs" crates/sdk/src/operations.rs
    rm -rf crates/sdk/src/models
    cp -R "$scratch/output/src/models" crates/sdk/src/models
fi
