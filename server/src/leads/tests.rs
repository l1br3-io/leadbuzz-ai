//! `leads`'s own tests: the phone number, and the intake on a database.

use super::phone::{is_e164, normalize_phone};

#[test]
fn spaces_dashes_and_dots_come_off_and_the_digits_stay() {
    assert_eq!(normalize_phone("+65 9123 4567"), "+6591234567");
    assert_eq!(normalize_phone("+65-9123.4567"), "+6591234567");
    assert!(is_e164("+6591234567"));
}

#[test]
fn brackets_come_off_but_no_country_code_goes_on() {
    assert_eq!(normalize_phone("(65) 9123 4567"), "6591234567");
    assert!(!is_e164("6591234567"));
}

#[test]
fn a_leading_zero_is_refused() {
    assert!(!is_e164("+0659123456"));
}

#[test]
fn fifteen_digits_are_the_most() {
    assert!(is_e164("+123456789012345"));
    assert!(!is_e164("+1234567890123456"));
}

#[test]
fn one_digit_is_enough_and_none_is_not() {
    assert!(is_e164("+1"));
    assert!(!is_e164("+"));
    assert!(!is_e164(""));
}

#[test]
fn a_letter_is_left_alone_and_refused() {
    assert_eq!(normalize_phone("+65 9123 ABC"), "+659123ABC");
    assert!(!is_e164("+659123ABC"));
}

#[test]
fn a_leading_00_stays() {
    assert_eq!(normalize_phone("0065 9123 4567"), "006591234567");
    assert!(!is_e164("006591234567"));
}

#[test]
fn a_slash_stays() {
    assert_eq!(normalize_phone("+65 9123/4567"), "+659123/4567");
    assert!(!is_e164("+659123/4567"));
}

#[test]
fn only_the_digits_zero_to_nine_count_as_digits() {
    // Arabic-Indic digits are digits to Unicode, and not to E.164.
    assert!(!is_e164("+١٢٣"));
}

#[test]
fn a_number_already_e164_is_left_as_it_is() {
    assert_eq!(normalize_phone("+6591234567"), "+6591234567");
}
