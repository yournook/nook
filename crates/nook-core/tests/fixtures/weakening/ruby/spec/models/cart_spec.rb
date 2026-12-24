# frozen_string_literal: true

require "rails_helper"

RSpec.describe Cart, type: :model do
  subject(:cart) { described_class.new(items) }

  let(:items) { [Item.new("pen", 150), Item.new("ink", 900)] }

  before do
    travel_to Time.zone.local(2026, 12, 24)
  end

  it { is_expected.to validate_presence_of(:currency) }

  it "adds the prices of its items" do
    expect(cart.total).to eq(1050)
    expect(cart).not_to be_empty
  end

  describe "#redeem" do
    context "with a coupon that is valid" do
      it "is cheaper" do
        expect { cart.redeem("HALF") }.to change(cart, :total).by(-525)
      end

      specify "the coupon is used up" do
        cart.redeem("HALF")
        cart.should be_redeemed
      end
    end

    example "refuses an old coupon" do
      expect { cart.redeem("OLD") }.to raise_error(Cart::Expired, <<~TEXT)
        The coupon OLD has expired.
      TEXT
    end
  end

  it_behaves_like "a list", 2
end
