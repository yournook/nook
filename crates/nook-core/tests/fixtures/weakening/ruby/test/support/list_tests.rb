# frozen_string_literal: true

# What holds for everything that has a list of items. Each class for tests includes it.
module ListTests
  def test_knows_how_many_items_it_has
    assert_equal list.items.size, list.count
  end

  def test_starts_with_its_first_item
    assert_same list.items.first, list.first
  end
end
