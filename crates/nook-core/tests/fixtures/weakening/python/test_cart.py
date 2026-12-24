"""The tests of the cart."""

import sys

import pytest
from hypothesis import given
from hypothesis import strategies as st

from shop.cart import Cart, CouponExpired, parse_price


@pytest.fixture
def cart():
    return Cart(currency="EUR")


def test_starts_empty(cart):
    assert cart.items == []
    assert cart.total() == 0


@pytest.mark.parametrize("text, cents", [("1.50", 150), ("0", 0), ("12", 1200)])
def test_parses_a_price(text, cents):
    assert parse_price(text) == cents


@given(st.integers(min_value=0), st.integers(min_value=0))
def test_the_order_does_not_matter(first, second):
    left, right = Cart(), Cart()
    left.add(first)
    left.add(second)
    right.add(second)
    right.add(first)
    assert left.total() == right.total()


@pytest.mark.anyio
async def test_asks_for_the_price_once(cart, mocker):
    fetch = mocker.patch("shop.cart.fetch_price", return_value=3)
    await cart.add_by_name("apple")
    fetch.assert_called_once_with("apple")
    assert cart.total() == 3


class TestCoupon:
    """A coupon changes the total of a cart."""

    def test_is_cheaper(self, cart):
        cart.add(10)
        cart.redeem("HALF")
        assert cart.total() == 5

    @pytest.mark.slow
    def test_refuses_an_expired_one(self, cart):
        with pytest.raises(CouponExpired, match="OLD"):
            cart.redeem("OLD")

    def test_warns_about_an_old_name(self, cart):
        with pytest.warns(DeprecationWarning):
            cart.use_coupon("HALF")
        if sys.version_info >= (3, 12):
            assert cart.redeemed == ["HALF"]
