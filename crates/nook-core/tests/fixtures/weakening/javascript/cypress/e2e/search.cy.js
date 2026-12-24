describe("Search", () => {
  beforeEach(() => {
    cy.visit("/search");
  });

  it("finds a page", () => {
    cy.get("[name=q]").type("nook{enter}");
    cy.get(".result").should("have.length", 3);
    cy.url().should("include", "q=nook");
  });

  it("says that there is nothing", () => {
    cy.get("[name=q]").type("zzz{enter}");
    cy.contains("No results").should("be.visible");
  });
});
