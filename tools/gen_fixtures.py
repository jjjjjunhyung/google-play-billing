#!/usr/bin/env python3
"""Generates the full-coverage fixtures under tests/fixtures.

For each resource and request body this crate models, the script walks its
schema in Google's discovery document and writes a JSON instance in which
every field is set to a made-up value. The tests parse these files and
serialize them again: a field the crate does not model, or models with the
wrong type, shows up as a difference.

It also writes enum_values.json, the constants the document lists for every
enum field of those resources. The tests check that each has a named variant.

And it writes methods.json: for each method of the parts of the API the crate
covers, where a call goes, its query parameters, and the types it takes and
gives, unless they have no members. The tests hold the calls of the crate
against it, so a method or a parameter that is new shows up too.

The document says nothing about the real-time developer notifications. Their
type codes come from Google's reference of them, a web page, and are written
to rtdn_codes.json. The tests check that the crate names the same codes.

Usage:
    python3 tools/gen_fixtures.py [path/to/discovery.json [path/to/rtdn-reference.html]]

What is not given is downloaded from Google. Run it before each release, then
fix whatever the tests report.
"""

import html
import json
import pathlib
import re
import sys
import urllib.request

DISCOVERY_URL = "https://androidpublisher.googleapis.com/$discovery/rest?version=v3"
RTDN_URL = "https://developer.android.com/google/play/billing/rtdn-reference?hl=en"
ROOTS = {
    "SubscriptionPurchaseV2": "subscription_purchase_v2.full.json",
    "ProductPurchaseV2": "product_purchase_v2.full.json",
    "VoidedPurchasesListResponse": "voided_purchases_list_response.full.json",
    "BatchGetOrdersResponse": "batch_get_orders_response.full.json",
    "SubscriptionPurchasesAcknowledgeRequest": "subscription_purchases_acknowledge_request.full.json",
    "ProductPurchasesAcknowledgeRequest": "product_purchases_acknowledge_request.full.json",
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
RESOURCES = ["externaltransactions", "orders", "purchases"]
OUT_DIR = pathlib.Path(__file__).resolve().parent.parent / "tests" / "fixtures"


def load(argv, position, url):
    """The text of the file given as an argument, or what is at the URL."""
    if len(argv) > position:
        return pathlib.Path(argv[position]).read_text(encoding="utf-8")
    with urllib.request.urlopen(url, timeout=30) as response:
        return response.read().decode("utf-8")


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


def type_with_members(schemas, node):
    """The name of the type a method takes or gives, if it has any members."""
    if node and schemas[node["$ref"]].get("properties"):
        return node["$ref"]
    return None


def query_parameters(method):
    """The query parameters of a method, with all but their descriptions."""
    return {
        name: {key: node[key] for key in node if key not in ("description", "location")}
        for name, node in method.get("parameters", {}).items()
        if node["location"] == "query"
    }


def collect_methods(schemas, resource, found):
    """Records the methods of a resource and of the resources under it."""
    for method in resource.get("methods", {}).values():
        found[method["id"]] = {
            "httpMethod": method["httpMethod"],
            "path": method.get("flatPath", method["path"]),
            "query": query_parameters(method),
            "request": type_with_members(schemas, method.get("request")),
            "response": type_with_members(schemas, method.get("response")),
        }
    for child in resource.get("resources", {}).values():
        collect_methods(schemas, child, found)


def notification_codes(page):
    """The type codes of the notifications, by name.

    The page lists them as "(4) SUBSCRIPTION_PURCHASED". The one reason of a
    refund stands in a sentence, as "CHARGEBACK (7)".
    """
    text = html.unescape(re.sub(r"<[^>]+>", "", page))
    found = [(name, code) for code, name in re.findall(r"\((\d+)\)\s+([A-Z][A-Z_]+)", text)]
    found += re.findall(r"([A-Z][A-Z_]+)\s+\((\d+)\)", text)
    return {name: int(code) for name, code in found}


def main(argv):
    discovery = json.loads(load(argv, 1, DISCOVERY_URL))
    codes = notification_codes(load(argv, 2, RTDN_URL))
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
    methods = {}
    for name in RESOURCES:
        collect_methods(schemas, discovery["resources"][name], methods)
    text = json.dumps(methods, indent=2, sort_keys=True) + "\n"
    (OUT_DIR / "methods.json").write_text(text, encoding="utf-8")
    print(f"methods.json: {len(methods)} methods")
    text = json.dumps(codes, indent=2, sort_keys=True) + "\n"
    (OUT_DIR / "rtdn_codes.json").write_text(text, encoding="utf-8")
    print(f"rtdn_codes.json: {len(codes)} codes")
    (OUT_DIR / "REVISION").write_text(discovery["revision"] + "\n", encoding="utf-8")


if __name__ == "__main__":
    main(sys.argv)
