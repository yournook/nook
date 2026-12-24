const { Cart } = require("../src/cart");
const { fetchPrice } = require("../src/prices");

jest.mock("../src/prices");

describe("Cart", () => {
  let cart;

  beforeEach(() => {
    cart = new Cart();
    fetchPrice.mockReset();
  });

  it("starts empty", () => {
    expect(cart.items).toEqual([]);
    expect(cart.total()).toBe(0);
  });

  test("asks for the price once", async () => {
    expect.assertions(2);
    fetchPrice.mockResolvedValue(3);
    await cart.add("apple");
    await cart.add("apple");
    expect(fetchPrice).toHaveBeenCalledTimes(1);
    expect(cart.total()).toBe(6);
  });

  it.each([[1, 3], [2, 6], [0, 0]])("costs the right sum for %i apples", (count, sum) => {
    cart.set("apple", { count, price: 3 });
    expect(cart.total()).toBe(sum);
  });

  describe("with a coupon", () => {
    it("is cheaper", () => {
      cart.set("apple", { count: 1, price: 10 });
      cart.redeem("HALF");
      expect(cart.total()).toBe(5);
    });

    it(`refuses ${"an expired one"}`, async () => {
      await expect(cart.redeem("OLD")).rejects.toThrow(/expired/);
    });
  });
});
