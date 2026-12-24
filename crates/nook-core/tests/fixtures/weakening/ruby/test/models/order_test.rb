# frozen_string_literal: true

require "test_helper"

class OrderTest < ActiveSupport::TestCase
  include ActiveJob::TestHelper
  include ListTests

  setup do
    @order = orders(:paid)
  end

  test "sends a receipt when it is paid" do
    assert_enqueued_with(job: ReceiptJob) do
      @order.pay!
    end
    assert_predicate @order, :paid?
  end

  test "cannot be paid twice" do
    @order.pay!
    assert_raises(Order::AlreadyPaid) { @order.pay! }
  end

  def test_total_has_the_tax
    assert_equal 1100, @order.total
    refute_nil @order.tax
  end
end
