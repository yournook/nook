"use strict";

const assert = require("node:assert");
const chai = require("chai");
const request = require("supertest");
const app = require("../lib/app");

const { expect } = chai;
chai.should();

describe("GET /users", function () {
  this.timeout(5000);

  before(async function () {
    await app.locals.db.seed();
  });

  it("answers with a list", async function () {
    const response = await request(app).get("/users");
    expect(response.status).to.equal(200);
    expect(response.body).to.be.an("array").that.is.not.empty;
    response.body[0].should.have.property("name");
  });

  it("knows each user once", async function () {
    const { body } = await request(app).get("/users");
    const ids = body.map((user) => user.id);
    assert.strictEqual(new Set(ids).size, ids.length);
  });

  context("without a session", function () {
    it("is refused", async function () {
      const response = await request(app).get("/users").set("Cookie", "");
      expect(response.unauthorized).to.be.true;
      assert(!response.body.users);
    });
  });
});
