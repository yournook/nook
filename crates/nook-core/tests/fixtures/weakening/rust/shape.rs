//! Tests of the areas and names of shapes, with test-case.

use shapes::{Shape, ShapeError};
use test_case::test_case;

/// The area is the product of both sides.
#[test_case(2, 3 => 6; "small")]
#[test_case(0, 3 => 0; "flat")]
#[test_case(10, 10 => 100)]
fn area_of_a_rectangle(width: u32, height: u32) -> u32 {
    let shape = Shape::rectangle(width, height);
    assert_eq!(shape.corners(), 4);
    shape.area()
}

/// A name can be written in several ways.
#[test_case("circle")]
#[test_case("Circle"; "upper case")]
#[test_case(" circle "; "spaces around it")]
fn finds_a_shape_by_its_name(name: &str) {
    let shape: Shape = name.parse().unwrap();
    assert!(shape.is_round());
    assert_eq!(shape.to_string(), "circle");
}

/// A side has a limit.
#[test_case(u32::MAX => Err(ShapeError::TooLarge); "too large")]
#[test_case(0 => matches Ok(_); "nothing")]
#[test_case(7 => with |shape: Result<Shape, _>| assert_eq!(shape.unwrap().area(), 49); "square")]
#[test_case(13 => panics "unlucky"; "unlucky")]
fn makes_a_square(side: u32) -> Result<Shape, ShapeError> {
    Shape::square(side)
}
