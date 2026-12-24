package cart_test

import (
	"errors"
	"testing"

	. "github.com/onsi/ginkgo/v2"
	. "github.com/onsi/gomega"

	. "example.com/shop/cart"
)

func TestCart(t *testing.T) {
	RegisterFailHandler(Fail)
	RunSpecs(t, "Cart")
}

var _ = Describe("Cart", func() {
	var cart *Cart

	BeforeEach(func() {
		cart = New()
	})

	It("starts empty", func() {
		Expect(cart.Items()).To(BeEmpty())
		Expect(cart.Total()).To(BeZero())
	})

	Context("with two items", func() {
		BeforeEach(func() {
			cart.Add("tea", 300)
			cart.Add("milk", 120)
		})

		It("sums the prices", func() {
			Expect(cart.Total()).To(Equal(420))
		})

		It("forgets an item that is removed", func() {
			cart.Remove("tea")
			Expect(cart.Items()).To(HaveLen(1))
			Ω(cart.Total()).Should(Equal(120))
		})

		When("the shop does not answer", Label("network"), func() {
			It("keeps the items", func() {
				if !hasNetwork() {
					Skip("needs a network")
				}
				err := cart.Order(closedShop())
				Expect(errors.Is(err, ErrNoAnswer)).To(BeTrue(), "got %v", err)
				Expect(cart.Items()).NotTo(BeEmpty())
			})
		})
	})

	DescribeTable("the discount",
		func(total, expected int) {
			Expect(Discount(total)).To(Equal(expected))
		},
		Entry("is nothing for a small cart", 1000, 0),
		Entry("is a tenth for a large one", 20000, 2000),
	)
})
