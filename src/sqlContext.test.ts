import { describe, expect, it } from "vitest";
import { clauseAt, keywordsFor } from "./sqlContext";

describe("clauseAt", () => {
  it("knows the start of a statement", () => {
    expect(clauseAt("")).toBe("start");
    expect(clauseAt("sel")).toBe("start");
    expect(clauseAt("select 1; ")).toBe("start");
    expect(clauseAt("select 1;\n  ins")).toBe("start");
  });

  it("follows the clauses of a select", () => {
    expect(clauseAt("select ")).toBe("select");
    expect(clauseAt("select id, na")).toBe("select");
    expect(clauseAt("select * from ")).toBe("from");
    expect(clauseAt("select * from users u ")).toBe("from");
    expect(clauseAt("select * from users u join orders o on ")).toBe("condition");
    expect(clauseAt("select * from users where ")).toBe("condition");
    expect(clauseAt("select * from users where a = 1 ")).toBe("condition");
    expect(clauseAt("select a from t group by ")).toBe("group");
    expect(clauseAt("select a from t group by a having ")).toBe("condition");
    expect(clauseAt("select a from t order by ")).toBe("order");
    expect(clauseAt("select a from t limit 10 ")).toBe("limit");
    expect(clauseAt("select a from t union ")).toBe("start");
  });

  it("does not count words in comments, strings or the word being typed", () => {
    expect(clauseAt("select 'from' -- where\n ")).toBe("select");
    expect(clauseAt("select * from t wh")).toBe("from");
  });

  it("looks only at the innermost open subquery", () => {
    expect(clauseAt("select * from t where id in (select ")).toBe("select");
    expect(clauseAt("select * from t where id in (select id from ")).toBe("from");
    expect(clauseAt("select * from t where id in (select id from u) ")).toBe("condition");
    expect(clauseAt("select count(")).toBe("select");
  });

  it("covers DML and DDL", () => {
    expect(clauseAt("insert ")).toBe("insert");
    expect(clauseAt("insert into t (a, b) ")).toBe("insert");
    expect(clauseAt("insert into t values (1) ")).toBe("values");
    expect(clauseAt("update t ")).toBe("update");
    expect(clauseAt("update t set a = 1 ")).toBe("condition");
    expect(clauseAt("update t set a = 1 where ")).toBe("condition");
    expect(clauseAt("delete ")).toBe("delete");
    expect(clauseAt("delete from t where x = 1 returning ")).toBe("returning");
    expect(clauseAt("create ")).toBe("create");
    expect(clauseAt("alter table t ")).toBe("alter");
    expect(clauseAt("drop ")).toBe("drop");
    expect(clauseAt("with x as (select 1) ")).toBe("with");
    expect(clauseAt("explain analyze select * from ")).toBe("from");
  });
});

describe("keywordsFor", () => {
  it("offers what makes sense in each place", () => {
    expect(keywordsFor("from").has("join")).toBe(true);
    expect(keywordsFor("from").has("insert")).toBe(false);
    expect(keywordsFor("condition").has("between")).toBe(true);
    expect(keywordsFor("start").has("select")).toBe(true);
    expect(keywordsFor("other").size).toBe(0);
  });
});
