package cart_test

import (
	"testing"
	"time"

	. "github.com/onsi/ginkgo/v2"
	. "github.com/onsi/gomega"

	"example.com/shop/cart"
)

func TestCart(t *testing.T) {
	RegisterFailHandler(Fail)
	RunSpecs(t, "Cart")
}

var _ = Describe("Cart", func() {
	var c *cart.Cart

	BeforeEach(func() {
		c = cart.New()
	})

	Context("when it is empty", func() {
		It("costs nothing", func() {
			Expect(c.Total()).To(BeZero())
			Expect(c.Items()).To(BeEmpty())
		})

		It("cannot be bought", func() {
			Expect(c.Buy()).To(MatchError(cart.ErrEmpty))
		})
	})

	Context("with two items", func() {
		BeforeEach(func() {
			c.Add("tea", 3)
			c.Add("cup", 8)
		})

		It("adds up the prices", func() {
			Expect(c.Total()).To(Equal(11))
		})

		It("forgets an item that is removed", func() {
			Expect(c.Remove("tea")).To(Succeed())
			Ω(c.Total()).Should(Equal(8))
			Ω(c.Items()).ShouldNot(ContainElement("tea"))
		})

		It("tells the shop when it is bought", func() {
			bought := make(chan int, 1)
			c.OnBuy(func(total int) { bought <- total })
			Expect(c.Buy()).To(Succeed())
			Eventually(bought).WithTimeout(time.Second).Should(Receive(Equal(11)))
		})
	})

	DescribeTable("discounts",
		func(code string, total int) {
			c.Add("pot", 100)
			Expect(c.Discount(code)).To(Succeed())
			Expect(c.Total()).To(Equal(total))
		},
		Entry("none", "", 100),
		Entry("a tenth", "TENTH", 90),
		Entry("half", "HALF", 50),
	)
})
