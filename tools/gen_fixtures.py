#!/usr/bin/env python3
"""Generates the full-coverage fixtures under tests/fixtures.

For each resource and request body this crate models, the script walks its
schema in Google's discovery document and writes a JSON instance in which
every field is set to a made-up value. The tests parse these files and
serialize them again: a field the crate does not model, or models with the
wrong type, shows up as a difference.

It also writes enum_values.json, the constants the document lists for every
enum field of those resources. The tests check that each has a named variant.

Usage:
    python3 tools/gen_fixtures.py [path/to/discovery.json]

Without an argument the discovery document is downloaded from Google. Run it
again when Google revises the API, then fix whatever the tests report.
"""

import json
import pathlib
import sys
import urllib.request

DISCOVERY_URL = "https://androidpublisher.googleapis.com/$discovery/rest?version=v3"
ROOTS = {
    "SubscriptionPurchaseV2": "subscription_purchase_v2.full.json",
    "ProductPurchaseV2": "product_purchase_v2.full.json",
    "VoidedPurchasesListResponse": "voided_purchases_list_response.full.json",
    "BatchGetOrdersResponse": "batch_get_orders_response.full.json",
    "CancelSubscriptionPurchaseRequest": "cancel_subscription_purchase_request.full.json",
    "RevokeSubscriptionPurchaseRequest": "revoke_subscription_purchase_request.full.json",
    "DeferSubscriptionPurchaseRequest": "defer_subscription_purchase_request.full.json",
    "DeferSubscriptionPurchaseResponse": "defer_subscription_purchase_response.full.json",
    "SchedulePlanTransitionRequest": "schedule_plan_transition_request.full.json",
    "SchedulePlanTransitionResponse": "schedule_plan_transition_response.full.json",
    "CancelPlanTransitionRequest": "cancel_plan_transition_request.full.json",
    "ActivateOfferTargetingRequest": "activate_offer_targeting_request.full.json",
    "DeactivateOfferTargetingRequest": "deactivate_offer_targeting_request.full.json",
    "OrdersReviewRefundRequest": "orders_review_refund_request.full.json",
    "ExternalTransaction": "external_transaction.full.json",
    "RefundExternalTransactionRequest": "refund_external_transaction_request.full.json",
}
OUT_DIR = pathlib.Path(__file__).resolve().parent.parent / "tests" / "fixtures"


def load_discovery(argv):
    if len(argv) > 1:
        return json.loads(pathlib.Path(argv[1]).read_text(encoding="utf-8"))
    with urllib.request.urlopen(DISCOVERY_URL, timeout=30) as response:
        return json.load(response)


def sample(schemas, node, name):
    if "$ref" in node:
        return sample_object(schemas, schemas[node["$ref"]])
    kind = node.get("type")
    if kind == "array":
        return [sample(schemas, node["items"], name)]
    if kind == "object":
        return sample_object(schemas, node)
    if "enum" in node:
        # The first value is the "unspecified" default, which Google omits.
        return node["enum"][1] if len(node["enum"]) > 1 else node["enum"][0]
    if kind == "boolean":
        return True
    if kind == "integer":
        return 7
    if kind == "number":
        return 1.5
    if kind == "string":
        value_format = node.get("format")
        if value_format == "google-datetime":
            # A trailing zero, which a time written with too few digits loses.
            return "2026-01-02T03:04:05.670Z"
        if value_format in ("int64", "uint64"):
            return "42"
        if value_format == "google-duration":
            # A trailing zero here too.
            return "42.670s"
        if value_format is not None:
            raise SystemExit(f"unhandled string format {value_format!r} on {name}")
        if name.endswith("Micros"):
            # An amount in micros, which the document types as a plain
            # string and the crate reads as a 64-bit integer.
            return "42"
        return f"{name}-value"
    raise SystemExit(f"unhandled type {kind!r} on {name}")


def sample_object(schemas, schema):
    return {
        name: sample(schemas, node, name)
        for name, node in sorted(schema.get("properties", {}).items())
    }


def collect_enums(schemas, label, node, visited, found):
    """Records the constants of every enum field reachable from a node."""
    if "$ref" in node:
        name = node["$ref"]
        if name not in visited:
            visited.add(name)
            collect_enums(schemas, name, schemas[name], visited, found)
        return
    if node.get("type") == "array":
        collect_enums(schemas, label, node["items"], visited, found)
        return
    if "enum" in node:
        found[label] = node["enum"]
    for name, child in sorted(node.get("properties", {}).items()):
        collect_enums(schemas, f"{label}.{name}", child, visited, found)


def main(argv):
    discovery = load_discovery(argv)
    schemas = discovery["schemas"]
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    enums = {}
    visited = set(ROOTS)
    for root, file_name in ROOTS.items():
        instance = sample_object(schemas, schemas[root])
        text = json.dumps(instance, indent=2, sort_keys=True) + "\n"
        (OUT_DIR / file_name).write_text(text, encoding="utf-8")
        collect_enums(schemas, root, schemas[root], visited, enums)
        print(f"{file_name}: revision {discovery['revision']}")
    text = json.dumps(enums, indent=2, sort_keys=True) + "\n"
    (OUT_DIR / "enum_values.json").write_text(text, encoding="utf-8")
    print(f"enum_values.json: {len(enums)} enum fields")
    (OUT_DIR / "REVISION").write_text(discovery["revision"] + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(sys.argv)
