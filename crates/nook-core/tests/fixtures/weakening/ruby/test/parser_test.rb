# frozen_string_literal: true

require "test/unit"
require "shop/parser"

class ParserTest < Test::Unit::TestCase
  def setup
    @parser = Shop::Parser.new
  end

  test "reads a line" do
    assert_equal ["pen", 2], @parser.read("pen x 2")
  end

  sub_test_case "with a wrong line" do
    def test_names_the_line
      error = assert_raise(Shop::ParseError) { @parser.read("pen x") }
      assert_equal 1, error.line
    end
  end
end
