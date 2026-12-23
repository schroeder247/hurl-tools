use super::*;
use crate::responses::jsonpath_completions;
use serde_json::json;

fn make_schema(json: serde_json::Value) -> LoadedSchema {
    let validator = jsonschema::validator_for(&json).unwrap();
    LoadedSchema {
        validator,
        schema_json: json,
        path: PathBuf::from("test.schema.json"),
    }
}

#[test]
fn schema_skeleton_follows_refs_all_of_and_arrays() {
    let schema = serde_json::json!({
        "allOf": [{ "$ref": "#/$defs/Base" }, { "properties": { "tags": { "type": "array", "items": { "type": "string" } } } }],
        "$defs": { "Base": { "type": "object", "properties": { "id": { "type": "integer" }, "owner": { "oneOf": [{ "type": "object", "properties": { "name": { "type": "string" } } }] } } } }
    });
    let v = schema_skeleton(&schema, &schema, 0);
    assert_eq!(
        v,
        serde_json::json!({ "id": 0, "owner": { "name": "" }, "tags": [""] })
    );
    let items = jsonpath_completions(&v, "$.owner.");
    assert_eq!(
        items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
        vec!["name"]
    );
}

#[test]
fn url_pattern_exact_path() {
    assert!(url_matches_pattern("https://api.com/users", "**/users"));
}

#[test]
fn url_pattern_wildcard_segment() {
    assert!(url_matches_pattern(
        "https://api.com/users/123",
        "**/users/*"
    ));
}

#[test]
fn url_pattern_double_star_prefix() {
    assert!(url_matches_pattern(
        "https://api.com/api/v1/users",
        "**/users"
    ));
}

#[test]
fn url_pattern_no_match() {
    assert!(!url_matches_pattern("https://api.com/posts", "**/users"));
}

#[test]
fn url_pattern_with_query_string() {
    assert!(url_matches_pattern(
        "https://api.com/users?page=1",
        "**/users"
    ));
}

#[test]
fn url_pattern_nested_wildcards() {
    assert!(url_matches_pattern(
        "https://api.com/api/posts/42/comments",
        "**/posts/*/comments"
    ));
}

#[test]
fn url_pattern_template_variable() {
    assert!(url_matches_pattern("{{host}}/users", "**/users"));
}

#[test]
fn snippet_string_basic() {
    let s = make_schema(json!({"type": "string"}));
    let result = s.generate_snippet(None);
    assert!(result.contains("${1:}"));
}

#[test]
fn snippet_string_email_no_defaults() {
    let s = make_schema(json!({"type": "string", "format": "email"}));
    let result = s.generate_snippet(None);
    assert!(
        !result.contains("user@example.com"),
        "No hardcoded defaults without defaults file"
    );
    assert!(result.contains("${1:}"));
}

#[test]
fn snippet_string_uri_no_defaults() {
    let s = make_schema(json!({"type": "string", "format": "uri"}));
    let result = s.generate_snippet(None);
    assert!(
        !result.contains("https://example.com"),
        "No hardcoded defaults without defaults file"
    );
    assert!(result.contains("${1:}"));
}

#[test]
fn snippet_integer() {
    let s = make_schema(json!({"type": "integer"}));
    let result = s.generate_snippet(None);
    assert!(result.contains("${1:0}"));
}

#[test]
fn snippet_boolean() {
    let s = make_schema(json!({"type": "boolean"}));
    let result = s.generate_snippet(None);
    assert!(result.contains("${1:true}"));
}

#[test]
fn snippet_object_simple() {
    let s = make_schema(json!({"type": "object", "properties": {"name": {"type": "string"}}}));
    let result = s.generate_snippet(None);
    assert!(result.contains("\"name\""));
}

#[test]
fn snippet_object_required_first() {
    let s = make_schema(json!({
        "type": "object",
        "properties": {"optional": {"type": "string"}, "required_field": {"type": "string"}},
        "required": ["required_field"]
    }));
    let result = s.generate_snippet(None);
    let req_pos = result.find("required_field").unwrap();
    let opt_pos = result.find("optional").unwrap();
    assert!(req_pos < opt_pos, "Required fields should come first");
}

#[test]
fn snippet_with_example() {
    let s = make_schema(json!({"type": "string", "example": "hello"}));
    let result = s.generate_snippet(None);
    assert!(result.contains("hello"));
}

#[test]
fn snippet_enum_is_a_choice_of_its_values() {
    let s = make_schema(json!({"type": "object", "properties": {
        "status": {"type": "string", "enum": ["available", "pending", "a,b"]},
        "one": {"type": "string", "enum": ["only"]}
    }}));
    let result = s.generate_snippet(None);
    assert!(
        result.contains(r#""status": "${2|available,pending,a\,b|}""#),
        "{result}"
    );
    assert!(
        result.contains(r#""one": "${1:only}""#) || result.contains(r#""one": "only""#),
        "{result}"
    );
}

#[test]
fn snippet_with_default() {
    let s = make_schema(json!({"type": "boolean", "default": false}));
    let result = s.generate_snippet(None);
    assert!(result.contains("false"));
}

#[test]
fn snippet_array() {
    let s = make_schema(json!({"type": "array", "items": {"type": "string"}}));
    let result = s.generate_snippet(None);
    assert!(result.contains("["));
    assert!(result.contains("]"));
}

#[test]
fn snippet_nested_object() {
    let s = make_schema(json!({
        "type": "object",
        "properties": {
            "address": {
                "type": "object",
                "properties": {"city": {"type": "string"}}
            }
        }
    }));
    let result = s.generate_snippet(None);
    assert!(result.contains("\"address\""));
    assert!(result.contains("\"city\""));
}

#[test]
fn snippet_colon_spacing() {
    let s = make_schema(json!({"type": "object", "properties": {"name": {"type": "string"}}}));
    let result = s.generate_snippet(None);
    assert!(result.contains("\": "), "Should have space after colon");
}

#[test]
fn example_json_simple() {
    let s = make_schema(
        json!({"type": "object", "properties": {"title": {"type": "string"}, "userId": {"type": "integer"}}, "required": ["title", "userId"]}),
    );
    let result = s.generate_example_json(None);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert!(parsed.is_object());
}

#[test]
fn example_json_nested() {
    let s = make_schema(
        json!({"type": "object", "properties": {"name": {"type": "string"}, "address": {"type": "object", "properties": {"city": {"type": "string"}}}}}),
    );
    let result = s.generate_example_json(None);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert!(parsed.get("address").unwrap().is_object());
}

#[test]
fn example_json_with_defaults() {
    let s = make_schema(
        json!({"type": "object", "properties": {"active": {"type": "boolean", "default": false}}}),
    );
    let result = s.generate_example_json(None);
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(
        parsed.get("active").unwrap(),
        &serde_json::Value::Bool(false)
    );
}

#[test]
fn type_default_lookup_format_match() {
    let mut map = serde_json::Map::new();
    map.insert(
        "string:email".to_string(),
        serde_json::json!("custom@test.com"),
    );
    map.insert("string".to_string(), serde_json::json!("fallback"));
    let result = lookup_type_default(Some(&map), "string", Some("email"));
    assert_eq!(result, Some(&serde_json::json!("custom@test.com")));
}

#[test]
fn type_default_lookup_type_only() {
    let mut map = serde_json::Map::new();
    map.insert("string".to_string(), serde_json::json!("plain"));
    let result = lookup_type_default(Some(&map), "string", None);
    assert_eq!(result, Some(&serde_json::json!("plain")));
}

#[test]
fn type_default_lookup_format_fallback_to_type() {
    let mut map = serde_json::Map::new();
    map.insert("string".to_string(), serde_json::json!("fallback"));
    // No "string:hostname" key, should fall back to "string"
    let result = lookup_type_default(Some(&map), "string", Some("hostname"));
    assert_eq!(result, Some(&serde_json::json!("fallback")));
}

#[test]
fn type_default_lookup_no_match() {
    let mut map = serde_json::Map::new();
    map.insert("integer".to_string(), serde_json::json!(42));
    let result = lookup_type_default(Some(&map), "string", None);
    assert_eq!(result, None);
}

#[test]
fn type_default_lookup_none_defaults() {
    let result = lookup_type_default(None, "string", Some("email"));
    assert_eq!(result, None);
}

#[test]
fn snippet_with_type_defaults_email() {
    let mut map = serde_json::Map::new();
    map.insert(
        "string:email".to_string(),
        serde_json::json!("admin@corp.com"),
    );
    let s = make_schema(json!({"type": "string", "format": "email"}));
    let result = s.generate_snippet(Some(&map));
    assert!(
        result.contains("admin@corp.com"),
        "Custom email default should be used"
    );
}

#[test]
fn snippet_with_type_defaults_integer() {
    let mut map = serde_json::Map::new();
    map.insert("integer".to_string(), serde_json::json!(42));
    let s = make_schema(json!({"type": "integer"}));
    let result = s.generate_snippet(Some(&map));
    assert!(
        result.contains("42"),
        "Custom integer default should be used"
    );
}

#[test]
fn example_json_with_type_defaults() {
    let mut map = serde_json::Map::new();
    map.insert(
        "string:email".to_string(),
        serde_json::json!("admin@corp.com"),
    );
    let s = make_schema(
        json!({"type": "object", "properties": {"email": {"type": "string", "format": "email"}}}),
    );
    let result = s.generate_example_json(Some(&map));
    let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
    assert_eq!(parsed.get("email").unwrap(), "admin@corp.com");
}

// -- Schema factory functions --

fn petstore_pet_schema() -> LoadedSchema {
    make_schema(json!({
        "type": "object",
        "x-url": "**/pet",
        "x-content-type": "application/json",
        "required": ["name", "photoUrls"],
        "properties": {
            "id": { "type": "integer", "format": "int64" },
            "name": { "type": "string", "example": "doggie" },
            "category": {
                "type": "object",
                "properties": {
                    "id": { "type": "integer" },
                    "name": { "type": "string" }
                }
            },
            "photoUrls": {
                "type": "array",
                "items": { "type": "string" }
            },
            "tags": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer" },
                        "name": { "type": "string" }
                    }
                }
            },
            "status": {
                "type": "string",
                "enum": ["available", "pending", "sold"]
            }
        }
    }))
}

fn train_booking_schema() -> LoadedSchema {
    make_schema(json!({
        "type": "object",
        "x-url": "**/bookings",
        "x-content-type": "application/json",
        "required": ["trip_id", "passenger_name"],
        "properties": {
            "trip_id": { "type": "string", "format": "uuid" },
            "passenger_name": { "type": "string" },
            "has_bicycle": { "type": "boolean", "default": false },
            "has_dog": { "type": "boolean", "default": false }
        }
    }))
}

fn train_payment_schema() -> LoadedSchema {
    make_schema(json!({
        "type": "object",
        "x-url": "**/bookings/*/payment",
        "x-content-type": "application/json",
        "required": ["amount", "currency", "source"],
        "properties": {
            "amount": { "type": "number" },
            "currency": { "type": "string", "enum": ["USD", "EUR", "GBP"] },
            "source": { "type": "string", "enum": ["card", "bank_account"] },
            "card_number": { "type": "string" },
            "exp_month": { "type": "integer", "minimum": 1 },
            "exp_year": { "type": "integer", "minimum": 2024 },
            "cvc": { "type": "string" }
        }
    }))
}

fn museum_event_schema() -> LoadedSchema {
    make_schema(json!({
        "type": "object",
        "x-url": "**/special-events",
        "x-content-type": "application/json",
        "required": ["name", "location", "eventType", "price"],
        "properties": {
            "name": { "type": "string", "example": "Mona Lisa Exclusive Viewing" },
            "location": { "type": "string", "example": "West Wing Gallery" },
            "eventType": { "type": "string", "enum": ["event", "exhibition", "workshop"] },
            "price": { "type": "number", "example": 25.0 },
            "description": { "type": "string" },
            "dates": {
                "type": "array",
                "items": {
                    "type": "object",
                    "properties": {
                        "startDate": { "type": "string", "format": "date-time" },
                        "endDate": { "type": "string", "format": "date-time" }
                    }
                }
            }
        }
    }))
}

fn museum_ticket_schema() -> LoadedSchema {
    make_schema(json!({
        "type": "object",
        "x-url": "**/tickets",
        "x-content-type": "application/json",
        "required": ["ticketType", "ticketDate", "eventId"],
        "properties": {
            "ticketType": { "type": "string", "enum": ["general", "member", "student", "senior"] },
            "ticketDate": { "type": "string", "format": "date" },
            "email": { "type": "string", "format": "email" },
            "eventId": { "type": "string", "format": "uuid" },
            "phone": { "type": "string" }
        }
    }))
}

// -- Schema Tests (Pass 1) --

#[test]
fn pass1_pet_snippet_required_first() {
    let s = petstore_pet_schema();
    let snippet = s.generate_snippet(None);
    let name_pos = snippet.find("\"name\"").unwrap();
    let photo_pos = snippet.find("\"photoUrls\"").unwrap();
    let category_pos = snippet.find("\"category\"").unwrap();
    let tags_pos = snippet.find("\"tags\"").unwrap();
    assert!(
        name_pos < category_pos,
        "required 'name' should come before optional 'category'"
    );
    assert!(
        photo_pos < tags_pos,
        "required 'photoUrls' should come before optional 'tags'"
    );
}

#[test]
fn pass1_pet_enum_status() {
    let s = petstore_pet_schema();
    let snippet = s.generate_snippet(None);
    // enum uses first value via value_to_snippet
    assert!(
        snippet.contains("available"),
        "status enum should contain 'available'"
    );
}

#[test]
fn pass1_pet_nested_category() {
    let s = petstore_pet_schema();
    let snippet = s.generate_snippet(None);
    assert!(
        snippet.contains("\"category\""),
        "snippet should contain category"
    );
    // category is an object, so it should have nested structure
    assert!(
        snippet.contains("\"category\": {"),
        "category should be nested object"
    );
}

#[test]
fn pass1_pet_array_photourls() {
    let s = petstore_pet_schema();
    let snippet = s.generate_snippet(None);
    assert!(
        snippet.contains("\"photoUrls\": ["),
        "photoUrls should be array"
    );
}

#[test]
fn pass1_url_matches_pet() {
    assert!(url_matches_pattern("{{host}}/v2/pet", "**/pet"));
}

#[test]
fn pass1_url_no_match_order() {
    assert!(!url_matches_pattern("{{host}}/v2/pet", "**/store/order"));
}

// -- Schema & Helper Tests (Pass 2) --

#[test]
fn pass2_booking_required_first() {
    let s = train_booking_schema();
    let snippet = s.generate_snippet(None);
    let trip_pos = snippet.find("\"trip_id\"").unwrap();
    let passenger_pos = snippet.find("\"passenger_name\"").unwrap();
    let bicycle_pos = snippet.find("\"has_bicycle\"").unwrap();
    let dog_pos = snippet.find("\"has_dog\"").unwrap();
    assert!(
        trip_pos < bicycle_pos,
        "required trip_id before optional has_bicycle"
    );
    assert!(
        passenger_pos < dog_pos,
        "required passenger_name before optional has_dog"
    );
}

#[test]
fn pass2_booking_uuid_format() {
    let s = train_booking_schema();
    let mut defaults = serde_json::Map::new();
    defaults.insert(
        "string:uuid".to_string(),
        serde_json::json!("00000000-0000-0000-0000-000000000000"),
    );
    let snippet = s.generate_snippet(Some(&defaults));
    assert!(
        snippet.contains("00000000-0000-0000-0000-000000000000"),
        "uuid format should use zero UUID from defaults"
    );
}

#[test]
fn pass2_booking_boolean_default() {
    let s = train_booking_schema();
    let snippet = s.generate_snippet(None);
    // has_bicycle has default=false, so snippet should contain false
    assert!(
        snippet.contains("false"),
        "has_bicycle default should be false"
    );
}

#[test]
fn pass2_booking_has_dog_default() {
    let s = train_booking_schema();
    let snippet = s.generate_snippet(None);
    // Both has_bicycle and has_dog have default=false
    let first_false = snippet.find("false").unwrap();
    let second_false = snippet[first_false + 5..].find("false");
    assert!(
        second_false.is_some(),
        "should have two false values for two boolean defaults"
    );
}

#[test]
fn pass2_payment_enum_currency() {
    let s = train_payment_schema();
    let snippet = s.generate_snippet(None);
    // enum uses first value
    assert!(
        snippet.contains("USD"),
        "currency enum should contain USD (first value)"
    );
}

#[test]
fn pass2_payment_enum_source() {
    let s = train_payment_schema();
    let snippet = s.generate_snippet(None);
    // enum uses first value
    assert!(
        snippet.contains("card"),
        "source enum should contain 'card' (first value)"
    );
}

#[test]
fn pass2_payment_min_year() {
    let s = train_payment_schema();
    let snippet = s.generate_snippet(None);
    assert!(snippet.contains("2024"), "exp_year minimum should use 2024");
}

#[test]
fn pass2_payment_min_month() {
    let s = train_payment_schema();
    let snippet = s.generate_snippet(None);
    // exp_month has minimum=1
    // In the snippet output: ${N:1} for minimum 1
    assert!(snippet.contains(":1}"), "exp_month minimum should use 1");
}

#[test]
fn pass2_payment_number_type() {
    let s = train_payment_schema();
    let snippet = s.generate_snippet(None);
    // amount type=number → uses 0 as default
    assert!(
        snippet.contains(":0}"),
        "amount should use 0 as default for number type"
    );
}

#[test]
fn pass2_url_matches_booking() {
    assert!(url_matches_pattern("{{api_base}}/bookings", "**/bookings"));
}

#[test]
fn pass2_url_matches_payment() {
    assert!(url_matches_pattern(
        "{{api_base}}/bookings/{{id}}/payment",
        "**/bookings/*/payment"
    ));
}

#[test]
fn pass2_url_no_match_wrong() {
    assert!(!url_matches_pattern("{{api_base}}/trips", "**/bookings"));
}

// -- Schema Tests (Pass 3) --

#[test]
fn pass3_event_required_order() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    let name_pos = snippet.find("\"name\"").unwrap();
    let location_pos = snippet.find("\"location\"").unwrap();
    let event_type_pos = snippet.find("\"eventType\"").unwrap();
    let price_pos = snippet.find("\"price\"").unwrap();
    // Optional fields
    let dates_pos = snippet.find("\"dates\"").unwrap();
    let desc_pos = snippet.find("\"description\"").unwrap();
    assert!(name_pos < dates_pos, "required name before optional dates");
    assert!(
        location_pos < desc_pos,
        "required location before optional description"
    );
    assert!(
        event_type_pos < dates_pos,
        "required eventType before optional dates"
    );
    assert!(
        price_pos < desc_pos,
        "required price before optional description"
    );
}

#[test]
fn pass3_event_enum_type() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    // enum uses first value
    assert!(
        snippet.contains("event"),
        "eventType enum should contain 'event'"
    );
}

#[test]
fn pass3_event_example_name() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    assert!(
        snippet.contains("Mona Lisa Exclusive Viewing"),
        "name example should be in snippet"
    );
}

#[test]
fn pass3_event_example_location() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    assert!(
        snippet.contains("West Wing Gallery"),
        "location example should be in snippet"
    );
}

#[test]
fn pass3_event_example_price() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    assert!(
        snippet.contains("25"),
        "price example (25.0) should be in snippet"
    );
}

#[test]
fn pass3_event_nested_dates() {
    let s = museum_event_schema();
    let snippet = s.generate_snippet(None);
    assert!(snippet.contains("\"dates\": ["), "dates should be array");
    assert!(
        snippet.contains("\"startDate\""),
        "dates items should have startDate"
    );
    assert!(
        snippet.contains("\"endDate\""),
        "dates items should have endDate"
    );
}

#[test]
fn pass3_ticket_enum_type() {
    let s = museum_ticket_schema();
    let snippet = s.generate_snippet(None);
    // enum uses first value
    assert!(
        snippet.contains("general"),
        "ticketType enum should contain 'general'"
    );
}

#[test]
fn pass3_ticket_date_format() {
    let s = museum_ticket_schema();
    let mut defaults = serde_json::Map::new();
    defaults.insert("string:date".to_string(), serde_json::json!("2024-01-01"));
    let snippet = s.generate_snippet(Some(&defaults));
    assert!(
        snippet.contains("2024-01-01"),
        "ticketDate date format should use 2024-01-01 from defaults"
    );
}

#[test]
fn pass3_ticket_email_format() {
    let s = museum_ticket_schema();
    let mut defaults = serde_json::Map::new();
    defaults.insert(
        "string:email".to_string(),
        serde_json::json!("user@example.com"),
    );
    let snippet = s.generate_snippet(Some(&defaults));
    assert!(
        snippet.contains("user@example.com"),
        "email format should use user@example.com from defaults"
    );
}

#[test]
fn pass3_ticket_uuid_format() {
    let s = museum_ticket_schema();
    let mut defaults = serde_json::Map::new();
    defaults.insert(
        "string:uuid".to_string(),
        serde_json::json!("00000000-0000-0000-0000-000000000000"),
    );
    let snippet = s.generate_snippet(Some(&defaults));
    assert!(
        snippet.contains("00000000-0000-0000-0000-000000000000"),
        "uuid format should use zero UUID from defaults"
    );
}

#[test]
fn pass3_url_matches_events() {
    assert!(url_matches_pattern(
        "{{museum_api}}/special-events",
        "**/special-events"
    ));
}

#[test]
fn pass3_url_matches_tickets() {
    assert!(url_matches_pattern("{{museum_api}}/tickets", "**/tickets"));
}

#[test]
fn docs_basic_string() {
    let schema = json!({ "type": "string" });
    let docs = build_schema_property_docs("name", &schema, "users", false);
    assert!(docs.contains("**\"name\"** — `string`"));
    assert!(docs.contains("**Required:** no"));
    assert!(docs.contains("*from users.schema.json*"));
}

#[test]
fn docs_with_format() {
    let schema = json!({ "type": "string", "format": "email" });
    let docs = build_schema_property_docs("email", &schema, "users", true);
    assert!(docs.contains("**\"email\"** — `string` (`email`)"));
    assert!(docs.contains("**Required:** yes"));
}

#[test]
fn docs_with_description() {
    let schema = json!({ "type": "string", "description": "User's email address" });
    let docs = build_schema_property_docs("email", &schema, "users", false);
    assert!(docs.contains("User's email address"));
}

#[test]
fn docs_with_constraints() {
    let schema = json!({ "type": "string", "minLength": 1, "maxLength": 255 });
    let docs = build_schema_property_docs("name", &schema, "users", false);
    assert!(docs.contains("**Constraints:** minLength: 1, maxLength: 255"));
}

#[test]
fn docs_with_enum() {
    let schema = json!({ "type": "string", "enum": ["admin", "user", "moderator"] });
    let docs = build_schema_property_docs("role", &schema, "users", false);
    assert!(docs.contains("**Enum:** `\"admin\"`, `\"user\"`, `\"moderator\"`"));
}

#[test]
fn docs_with_example() {
    let schema = json!({ "type": "string", "format": "email", "example": "user@example.com" });
    let docs = build_schema_property_docs("email", &schema, "users", true);
    assert!(docs.contains("**Example:** `\"user@example.com\"`"));
}

#[test]
fn docs_with_pattern() {
    let schema = json!({ "type": "string", "pattern": "^[a-z]+$" });
    let docs = build_schema_property_docs("slug", &schema, "posts", false);
    assert!(docs.contains("pattern: `^[a-z]+$`"));
}

#[test]
fn docs_array_with_items() {
    let schema = json!({ "type": "array", "items": { "type": "string", "format": "uri" } });
    let docs = build_schema_property_docs("links", &schema, "posts", false);
    assert!(docs.contains("**Items:** `string` (`uri`)"));
}

#[test]
fn docs_with_default() {
    let schema = json!({ "type": "boolean", "default": true });
    let docs = build_schema_property_docs("active", &schema, "users", false);
    assert!(docs.contains("**Default:** `true`"));
}

#[test]
fn docs_with_min_max() {
    let schema = json!({ "type": "integer", "minimum": 1, "maximum": 12 });
    let docs = build_schema_property_docs("month", &schema, "payment", false);
    assert!(docs.contains("minimum: 1, maximum: 12"));
}

#[test]
fn detail_basic_type() {
    let schema = json!({ "type": "string" });
    let detail = build_schema_detail_summary(&schema, "users");
    assert!(detail.starts_with("string"));
    assert!(detail.contains("users"));
}

#[test]
fn detail_with_format() {
    let schema = json!({ "type": "string", "format": "email" });
    let detail = build_schema_detail_summary(&schema, "users");
    assert!(detail.contains("string (email)"));
    assert!(detail.contains("users"));
}

#[test]
fn detail_with_enum() {
    let schema = json!({ "type": "string", "enum": ["a", "b", "c"] });
    let detail = build_schema_detail_summary(&schema, "payment");
    assert!(detail.contains("string enum(3)"));
    assert!(detail.contains("payment"));
}

#[test]
fn detail_with_range() {
    let schema = json!({ "type": "integer", "minimum": 1, "maximum": 12 });
    let detail = build_schema_detail_summary(&schema, "payment");
    assert!(detail.contains("integer [1..12]"));
    assert!(detail.contains("payment"));
}

#[test]
fn detail_array_type() {
    let schema = json!({ "type": "array" });
    let detail = build_schema_detail_summary(&schema, "posts");
    assert!(detail.starts_with("array"));
    assert!(detail.contains("posts"));
}
