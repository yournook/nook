package cart_test

import (
	"time"

	"github.com/onsi/ginkgo/v2"
	"github.com/onsi/gomega"

	"example.com/shop/cart"
)

var _ = ginkgo.Describe("An order", ginkgo.Ordered, func() {
	var order *cart.Order

	ginkgo.It("is sent once", func() {
		order = cart.Send(cart.New())
		gomega.Eventually(order.State).WithTimeout(time.Minute).Should(gomega.Equal(cart.Sent))
		gomega.Consistently(order.Deliveries).Should(gomega.Equal(1))
	})

	ginkgo.It("can be canceled", func() {
		gomega.Expect(order.Cancel()).To(gomega.Succeed())
		if order.State() != cart.Canceled {
			ginkgo.Fail("the order goes on")
		}
	})
})
