//! Typed table definitions, generated from the embedded migrations with
//! `cargo run --bin xtask -- schema` (scratch db → `diesel print-schema`). The
//! migration DDL is snake_case, so the generated identifiers need no transform.
//! Do not edit by hand; `--check` verifies the file matches the migrations.

// @generated automatically by Diesel CLI.

diesel::table! {
    battery (id) {
        id -> BigInt,
        name -> Text,
        capacity -> BigInt,
        cells -> BigInt,
        import_id -> Nullable<BigInt>,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    flight (id) {
        id -> BigInt,
        model_id -> BigInt,
        date -> Timestamp,
        duration -> BigInt,
        min_voltage -> Nullable<Double>,
        max_current -> Nullable<Double>,
        max_power -> Nullable<Double>,
        charge_used -> Nullable<Double>,
        max_rpm -> Nullable<BigInt>,
        import_id -> Nullable<BigInt>,
        battery_id -> Nullable<BigInt>,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    flight_source (id) {
        id -> BigInt,
        flight_id -> BigInt,
        fingerprint -> Text,
    }
}

diesel::table! {
    flight_telemetry_point (id) {
        id -> BigInt,
        flight_id -> BigInt,
        timestamp -> Timestamp,
        current -> Double,
        voltage -> Double,
        charge_used -> Double,
        headspeed -> BigInt,
        pwm -> BigInt,
        temp -> Double,
    }
}

diesel::table! {
    import (id) {
        id -> BigInt,
        format -> Text,
        description -> Nullable<Text>,
        raw_data_path -> Text,
        created_at -> Timestamp,
        updated_at -> Timestamp,
        status -> Text,
        phase -> Nullable<Text>,
        message -> Nullable<Text>,
        processed -> Nullable<BigInt>,
        total -> Nullable<BigInt>,
        error_message -> Nullable<Text>,
        warnings -> Nullable<Text>,
        finished_at -> Nullable<Timestamp>,
    }
}

diesel::table! {
    maintenance_record (id) {
        id -> BigInt,
        model_id -> BigInt,
        date -> Timestamp,
        description -> Text,
        hours_at_maintenance -> Double,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    model (id) {
        id -> BigInt,
        name -> Text,
        maintenance_interval -> Nullable<Double>,
        last_maintenance -> Nullable<Timestamp>,
        import_id -> Nullable<BigInt>,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    model_import_rule (id) {
        id -> BigInt,
        source_key -> Text,
        source_name -> Text,
        target_model_id -> Nullable<BigInt>,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    model_photo (id) {
        id -> BigInt,
        model_id -> BigInt,
        filename -> Text,
        original_name -> Text,
        created_at -> Timestamp,
        is_cover -> Bool,
    }
}

diesel::joinable!(battery -> import (import_id));
diesel::joinable!(flight -> battery (battery_id));
diesel::joinable!(flight -> import (import_id));
diesel::joinable!(flight -> model (model_id));
diesel::joinable!(flight_source -> flight (flight_id));
diesel::joinable!(flight_telemetry_point -> flight (flight_id));
diesel::joinable!(maintenance_record -> model (model_id));
diesel::joinable!(model -> import (import_id));
diesel::joinable!(model_import_rule -> model (target_model_id));
diesel::joinable!(model_photo -> model (model_id));

diesel::allow_tables_to_appear_in_same_query!(
    battery,flight,flight_source,flight_telemetry_point,import,maintenance_record,model,model_import_rule,model_photo,);
