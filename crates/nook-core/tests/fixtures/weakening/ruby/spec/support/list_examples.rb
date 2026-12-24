# frozen_string_literal: true

RSpec.shared_examples "a list" do |count|
  it "knows how many items it has" do
    expect(subject.count).to eq(count)
  end

  context "without items" do
    let(:items) { [] }

    it "is empty" do
      expect(subject).to be_empty
    end
  end
end
