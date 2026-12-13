import test from "node:test";

test("unprintable failure", () => {
    throw { toString() { throw new Error("reporter conversion failure"); } };
});
