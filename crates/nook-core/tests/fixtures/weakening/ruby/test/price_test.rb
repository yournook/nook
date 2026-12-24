# frozen_string_literal: true

require "minitest/autorun"
require "shop/price"

class PriceTest < Minitest::Test
  def setup
    @price = Shop::Price.parse("12.50")
  end

  def test_reads_a_price
    assert_equal 1250, @price.cents
  end

  def test_refuses_text
    error = assert_raises(ArgumentError) { Shop::Price.parse("free") }
    assert_match(/free/, error.message)
  end
end

describe Shop::Price do
  before do
    @price = Shop::Price.new(300)
  end

  it "is written with two digits" do
    _(@price.to_s).must_equal "3.00"
    _(@price.to_s).wont_include "$"
  end
end
