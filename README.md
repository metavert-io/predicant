# Predicant

**Prediction markets where code, not a committee, decides the outcome.**

Predicant is an open prediction-market protocol on Solana, built as a public good:

- **Outcomes settled by code.** Every market's rule is fixed at creation and hashed into its event id.
  Price markets settle from Pyth readings verified on-chain; on-chain markets settle from SPL token
  state. Anyone can post the reading and anyone can settle. There is no admin key.
- **Fair batches.** Orders collect for a few slots and clear together. Everyone buying or selling YES
  in a batch pays the same price, and the YES and NO sides split the batch's cost by their Shapley
  values, so being first or faster earns nothing.
- **Known worst case for liquidity.** An LMSR market maker funded by the market's creator. The most
  the creator can lose is fixed before the market opens: b·ln(1/min(p, 1−p)).
- **API-first.** Every action is a Solana instruction, and an open gateway offers REST, WebSocket,
  unsigned transactions and an MCP server for AI agents. Anyone can run the gateway.

> Status: hackathon build, unaudited, devnet only.

More documentation is on the way.
