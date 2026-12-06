/**
 * Program IDL in camelCase format in order to be used in JS/TS.
 *
 * Note that this is only a type helper and is not the actual IDL. The original
 * IDL can be found at `target/idl/predicant.json`.
 */
export type Predicant = {
  "address": "9eStGuv98oXBk3oLQv3SAJ5JacNh5ET5NVLAWtWUBhjy",
  "metadata": {
    "name": "predicant",
    "version": "0.1.0",
    "spec": "0.1.0",
    "description": "Predicant: a decentralized prediction-market protocol on Solana where code settles every outcome",
    "repository": "https://github.com/metavert-io/predicant"
  },
  "instructions": [
    {
      "name": "addStake",
      "discriminator": [
        58,
        135,
        189,
        105,
        160,
        120,
        165,
        224
      ],
      "accounts": [
        {
          "name": "operator",
          "writable": true,
          "signer": true,
          "relations": [
            "witness"
          ]
        },
        {
          "name": "witness",
          "writable": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "amount",
          "type": "u64"
        }
      ]
    },
    {
      "name": "checkVolume",
      "docs": [
        "Price markets: witnesses show the token's daily volume meets the minimum."
      ],
      "discriminator": [
        3,
        3,
        79,
        41,
        69,
        198,
        99,
        231
      ],
      "accounts": [
        {
          "name": "submitter",
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        }
      ],
      "args": [
        {
          "name": "source",
          "type": "u8"
        },
        {
          "name": "sightings",
          "type": {
            "vec": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        }
      ]
    },
    {
      "name": "claimOrder",
      "docs": [
        "Deliver a cleared order's tokens or collateral to its owner. Anyone may call."
      ],
      "discriminator": [
        164,
        202,
        83,
        197,
        77,
        171,
        96,
        234
      ],
      "accounts": [
        {
          "name": "payer",
          "docs": [
            "Anyone may push a claim; they pay rent for any token account it creates."
          ],
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true,
          "relations": [
            "batch"
          ]
        },
        {
          "name": "batch",
          "writable": true
        },
        {
          "name": "owner"
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "outcomeMint",
          "docs": [
            "The outcome mint of the order's side."
          ],
          "writable": true
        },
        {
          "name": "ownerCollateral",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "account",
                "path": "owner"
              },
              {
                "kind": "account",
                "path": "collateralProgram"
              },
              {
                "kind": "account",
                "path": "collateralMint"
              }
            ],
            "program": {
              "kind": "const",
              "value": [
                140,
                151,
                37,
                143,
                78,
                36,
                137,
                241,
                187,
                61,
                16,
                41,
                20,
                142,
                13,
                131,
                11,
                90,
                19,
                153,
                218,
                255,
                16,
                132,
                4,
                142,
                123,
                216,
                219,
                233,
                248,
                89
              ]
            }
          }
        },
        {
          "name": "ownerOutcome",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "account",
                "path": "owner"
              },
              {
                "kind": "account",
                "path": "outcomeProgram"
              },
              {
                "kind": "account",
                "path": "outcomeMint"
              }
            ],
            "program": {
              "kind": "const",
              "value": [
                140,
                151,
                37,
                143,
                78,
                36,
                137,
                241,
                187,
                61,
                16,
                41,
                20,
                142,
                13,
                131,
                11,
                90,
                19,
                153,
                218,
                255,
                16,
                132,
                4,
                142,
                123,
                216,
                219,
                233,
                248,
                89
              ]
            }
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrowOutcome",
          "docs": [
            "The market's escrow for the order's outcome token (returns excluded sells)."
          ],
          "writable": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        },
        {
          "name": "associatedTokenProgram",
          "address": "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "index",
          "type": "u8"
        }
      ]
    },
    {
      "name": "clearBatch",
      "docs": [
        "Clear a closed batch at one price per side. The program leaves out only",
        "the orders whose limits cannot be met; anyone may call it."
      ],
      "discriminator": [
        194,
        215,
        191,
        209,
        220,
        20,
        81,
        102
      ],
      "accounts": [
        {
          "name": "keeper",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true,
          "relations": [
            "batch"
          ]
        },
        {
          "name": "batch",
          "writable": true
        },
        {
          "name": "collateralMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "yesMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "noMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "feeVault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  102,
                  101,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrowYes",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119,
                  95,
                  121,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrowNo",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119,
                  95,
                  110,
                  111
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "keeperCollateral",
          "docs": [
            "Where the keeper's share of the batch fees goes."
          ],
          "writable": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        }
      ],
      "args": []
    },
    {
      "name": "closeBatch",
      "docs": [
        "Close a fully claimed batch and return its rent to whoever opened it."
      ],
      "discriminator": [
        166,
        174,
        35,
        253,
        209,
        211,
        181,
        28
      ],
      "accounts": [
        {
          "name": "openedBy",
          "writable": true
        },
        {
          "name": "batch",
          "writable": true
        }
      ],
      "args": []
    },
    {
      "name": "contradictWeb",
      "docs": [
        "During the challenge window, post f + 1 listed witnesses' opposite",
        "readings (final result: from around the claim; before-deadline NO: that",
        "the condition held before close). The market will settle INVALID. A",
        "before-deadline YES can't be challenged."
      ],
      "discriminator": [
        106,
        102,
        179,
        242,
        78,
        83,
        147,
        65
      ],
      "accounts": [
        {
          "name": "challenger",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "record",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  101,
                  98,
                  112,
                  114,
                  111,
                  111,
                  102
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "source",
          "docs": [
            "The challenged source's integrity record; created here if no market has",
            "used this host yet."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  111,
                  117,
                  114,
                  99,
                  101
                ]
              },
              {
                "kind": "arg",
                "path": "hostHash"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "hostHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "source",
          "type": "u8"
        },
        {
          "name": "sightings",
          "type": {
            "vec": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        }
      ]
    },
    {
      "name": "createMarket",
      "docs": [
        "Create a market for an event. `event_id` must equal sha256(borsh(spec))."
      ],
      "discriminator": [
        103,
        226,
        97,
        235,
        200,
        188,
        251,
        254
      ],
      "accounts": [
        {
          "name": "creator",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  109,
                  97,
                  114,
                  107,
                  101,
                  116
                ]
              },
              {
                "kind": "arg",
                "path": "eventId"
              },
              {
                "kind": "account",
                "path": "creator"
              }
            ]
          }
        },
        {
          "name": "collateralMint"
        },
        {
          "name": "yesMint",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  121,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "noMint",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  110,
                  111
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "eventId",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "spec",
          "type": {
            "defined": {
              "name": "eventSpec"
            }
          }
        },
        {
          "name": "params",
          "type": {
            "defined": {
              "name": "marketParams"
            }
          }
        }
      ]
    },
    {
      "name": "creatorWithdraw",
      "docs": [
        "Creator takes fees, and after settlement any collateral beyond what winners can claim."
      ],
      "discriminator": [
        92,
        117,
        206,
        254,
        174,
        108,
        37,
        106
      ],
      "accounts": [
        {
          "name": "creator",
          "signer": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "yesMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "noMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "feeVault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  102,
                  101,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "docs": [
            "Holds the unspent witness budget and clearing reserve."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "creatorCollateral",
          "writable": true
        },
        {
          "name": "collateralProgram"
        }
      ],
      "args": []
    },
    {
      "name": "observeAccount",
      "docs": [
        "Read the rule's mint supply or token balance for an on-chain-state market."
      ],
      "discriminator": [
        147,
        190,
        254,
        96,
        234,
        162,
        212,
        224
      ],
      "accounts": [
        {
          "name": "observer",
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "target"
        },
        {
          "name": "instructions",
          "address": "Sysvar1nstructions1111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "observePyth",
      "docs": [
        "Post a verified Pyth reading for one of a price market's three reading times."
      ],
      "discriminator": [
        129,
        98,
        170,
        150,
        134,
        39,
        213,
        124
      ],
      "accounts": [
        {
          "name": "observer",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "readings",
          "docs": [
            "The market's readings; created by whoever posts the first one."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  114,
                  101,
                  97,
                  100,
                  105,
                  110,
                  103,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "priceUpdate"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "slotIndex",
          "type": "u8"
        }
      ]
    },
    {
      "name": "observeWeb",
      "docs": [
        "Post witness evidence for a web-proof market's outcome: `claim` HOLDS",
        "(YES, readings before close) or DOES_NOT_HOLD (NO, readings at or after",
        "close, within the grace period). A contradiction window follows."
      ],
      "discriminator": [
        150,
        133,
        5,
        224,
        27,
        44,
        211,
        231
      ],
      "accounts": [
        {
          "name": "observer",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "record",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  101,
                  98,
                  112,
                  114,
                  111,
                  111,
                  102
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "source",
          "docs": [
            "The source's integrity record (host of the posted source's URL)."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  111,
                  117,
                  114,
                  99,
                  101
                ]
              },
              {
                "kind": "arg",
                "path": "hostHash"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "hostHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "source",
          "type": "u8"
        },
        {
          "name": "claim",
          "type": "u8"
        },
        {
          "name": "sightings",
          "type": {
            "vec": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        }
      ]
    },
    {
      "name": "openMarket",
      "docs": [
        "Create the market's token accounts and fund its subsidy and keeper bounty.",
        "Web-proof markets pass the SOL/USD price account and their listed",
        "witnesses as remaining accounts: the market's money is capped at 20",
        "times its cheapest quorum's stake (see `stake_cap`)."
      ],
      "discriminator": [
        116,
        19,
        123,
        75,
        217,
        244,
        69,
        44
      ],
      "accounts": [
        {
          "name": "creator",
          "writable": true,
          "signer": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "yesMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "noMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "feeVault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  102,
                  101,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrowYes",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119,
                  95,
                  121,
                  101,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrowNo",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119,
                  95,
                  110,
                  111
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "creatorCollateral",
          "writable": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "payWitness",
      "docs": [
        "Pay a listed witness its fixed fee for one timely signed reading (any result)."
      ],
      "discriminator": [
        117,
        153,
        48,
        151,
        95,
        116,
        183,
        227
      ],
      "accounts": [
        {
          "name": "submitter",
          "docs": [
            "Anyone may submit a witness's reading on its behalf."
          ],
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "witness",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  105,
                  116,
                  110,
                  101,
                  115,
                  115
                ]
              },
              {
                "kind": "arg",
                "path": "address"
              }
            ]
          }
        },
        {
          "name": "receipt",
          "docs": [
            "One payment per witness per market."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  114,
                  101,
                  99,
                  101,
                  105,
                  112,
                  116
                ]
              },
              {
                "kind": "const",
                "value": [
                  119,
                  105,
                  116,
                  110,
                  101,
                  115,
                  115,
                  45,
                  112,
                  97,
                  121
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "arg",
                "path": "address"
              }
            ]
          }
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "operatorCollateral",
          "docs": [
            "Paid to the witness's operator, never to the submitter."
          ],
          "writable": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "address",
          "type": {
            "array": [
              "u8",
              20
            ]
          }
        },
        {
          "name": "result",
          "type": "u8"
        },
        {
          "name": "sighting",
          "type": {
            "defined": {
              "name": "sighting"
            }
          }
        },
        {
          "name": "source",
          "type": "u8"
        }
      ]
    },
    {
      "name": "placeOrder",
      "docs": [
        "Add an order to the open batch (or open the next batch)."
      ],
      "discriminator": [
        51,
        194,
        155,
        175,
        109,
        130,
        96,
        106
      ],
      "accounts": [
        {
          "name": "owner",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "batch",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  98,
                  97,
                  116,
                  99,
                  104
                ]
              },
              {
                "kind": "account",
                "path": "market"
              },
              {
                "kind": "arg",
                "path": "batchId"
              }
            ]
          }
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "ownerCollateral",
          "docs": [
            "Buys: the collateral account the limit is escrowed from."
          ],
          "writable": true,
          "optional": true
        },
        {
          "name": "outcomeMint",
          "docs": [
            "Sells: the outcome mint, the owner's outcome account and the market's escrow for it."
          ],
          "optional": true
        },
        {
          "name": "ownerOutcome",
          "writable": true,
          "optional": true
        },
        {
          "name": "escrowOutcome",
          "writable": true,
          "optional": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "batchId",
          "type": "u64"
        },
        {
          "name": "side",
          "type": "u8"
        },
        {
          "name": "isBuy",
          "type": "bool"
        },
        {
          "name": "shares",
          "type": "u64"
        },
        {
          "name": "limit",
          "type": "u64"
        }
      ]
    },
    {
      "name": "recordOpenPrice",
      "docs": [
        "Price markets: a fresh verified Pyth reading becomes the opening price,",
        "with witnesses showing the token's price agrees with it."
      ],
      "discriminator": [
        115,
        40,
        135,
        25,
        30,
        123,
        43,
        205
      ],
      "accounts": [
        {
          "name": "submitter",
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "priceUpdate"
        }
      ],
      "args": [
        {
          "name": "source",
          "type": "u8"
        },
        {
          "name": "sightings",
          "type": {
            "vec": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        }
      ]
    },
    {
      "name": "redeem",
      "docs": [
        "Exchange outcome tokens for collateral after settlement."
      ],
      "discriminator": [
        184,
        12,
        86,
        149,
        70,
        196,
        97,
        225
      ],
      "accounts": [
        {
          "name": "owner",
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "yesMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "noMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "ownerCollateral",
          "writable": true
        },
        {
          "name": "ownerYes",
          "docs": [
            "Only needed when redeeming YES."
          ],
          "writable": true,
          "optional": true
        },
        {
          "name": "ownerNo",
          "docs": [
            "Only needed when redeeming NO."
          ],
          "writable": true,
          "optional": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        }
      ],
      "args": [
        {
          "name": "yes",
          "type": "u64"
        },
        {
          "name": "no",
          "type": "u64"
        }
      ]
    },
    {
      "name": "registerWitness",
      "docs": [
        "Register a witness key (with proof that the caller holds it) and its SOL stake."
      ],
      "discriminator": [
        15,
        169,
        176,
        40,
        255,
        146,
        11,
        147
      ],
      "accounts": [
        {
          "name": "operator",
          "writable": true,
          "signer": true
        },
        {
          "name": "witness",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  105,
                  116,
                  110,
                  101,
                  115,
                  115
                ]
              },
              {
                "kind": "arg",
                "path": "address"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "address",
          "type": {
            "array": [
              "u8",
              20
            ]
          }
        },
        {
          "name": "proof",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        },
        {
          "name": "name",
          "type": "string"
        },
        {
          "name": "endpoint",
          "type": "string"
        },
        {
          "name": "stake",
          "type": "u64"
        },
        {
          "name": "maxObligationSecs",
          "type": "u32"
        }
      ]
    },
    {
      "name": "reportRetraction",
      "docs": [
        "After a final-result market settled YES, f + 1 of its witnesses show a",
        "source that supplied the evidence no longer shows what settled it."
      ],
      "discriminator": [
        206,
        175,
        208,
        20,
        235,
        167,
        138,
        93
      ],
      "accounts": [
        {
          "name": "reporter",
          "writable": true,
          "signer": true
        },
        {
          "name": "market"
        },
        {
          "name": "record",
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  101,
                  98,
                  112,
                  114,
                  111,
                  111,
                  102
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "source",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  115,
                  111,
                  117,
                  114,
                  99,
                  101
                ]
              },
              {
                "kind": "arg",
                "path": "hostHash"
              }
            ]
          }
        },
        {
          "name": "receipt",
          "docs": [
            "One retraction counted per market and source."
          ],
          "writable": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "hostHash",
          "type": {
            "array": [
              "u8",
              32
            ]
          }
        },
        {
          "name": "sourceIndex",
          "type": "u8"
        },
        {
          "name": "sightings",
          "type": {
            "vec": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        }
      ]
    },
    {
      "name": "requestUnbond",
      "docs": [
        "Stop attesting; the stake unlocks after the unbonding period."
      ],
      "discriminator": [
        11,
        35,
        179,
        103,
        226,
        159,
        251,
        63
      ],
      "accounts": [
        {
          "name": "operator",
          "writable": true,
          "signer": true,
          "relations": [
            "witness"
          ]
        },
        {
          "name": "witness",
          "writable": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    },
    {
      "name": "setTradingEnd",
      "docs": [
        "Before opening, the creator may stop trading before close",
        "(`trading_end_ts`, created < it <= close; 0 = at close)."
      ],
      "discriminator": [
        40,
        30,
        211,
        183,
        150,
        245,
        215,
        39
      ],
      "accounts": [
        {
          "name": "creator",
          "signer": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "market",
          "writable": true
        }
      ],
      "args": [
        {
          "name": "tradingEndTs",
          "type": "i64"
        }
      ]
    },
    {
      "name": "sets",
      "docs": [
        "Mint (`mint = true`) or redeem complete YES+NO sets at exactly 1 collateral each."
      ],
      "discriminator": [
        213,
        194,
        112,
        0,
        200,
        28,
        196,
        84
      ],
      "accounts": [
        {
          "name": "owner",
          "writable": true,
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "yesMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "noMint",
          "writable": true,
          "relations": [
            "market"
          ]
        },
        {
          "name": "vault",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  118,
                  97,
                  117,
                  108,
                  116
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "ownerCollateral",
          "writable": true
        },
        {
          "name": "ownerYes",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "account",
                "path": "owner"
              },
              {
                "kind": "account",
                "path": "outcomeProgram"
              },
              {
                "kind": "account",
                "path": "yesMint"
              }
            ],
            "program": {
              "kind": "const",
              "value": [
                140,
                151,
                37,
                143,
                78,
                36,
                137,
                241,
                187,
                61,
                16,
                41,
                20,
                142,
                13,
                131,
                11,
                90,
                19,
                153,
                218,
                255,
                16,
                132,
                4,
                142,
                123,
                216,
                219,
                233,
                248,
                89
              ]
            }
          }
        },
        {
          "name": "ownerNo",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "account",
                "path": "owner"
              },
              {
                "kind": "account",
                "path": "outcomeProgram"
              },
              {
                "kind": "account",
                "path": "noMint"
              }
            ],
            "program": {
              "kind": "const",
              "value": [
                140,
                151,
                37,
                143,
                78,
                36,
                137,
                241,
                187,
                61,
                16,
                41,
                20,
                142,
                13,
                131,
                11,
                90,
                19,
                153,
                218,
                255,
                16,
                132,
                4,
                142,
                123,
                216,
                219,
                233,
                248,
                89
              ]
            }
          }
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "outcomeProgram",
          "address": "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
        },
        {
          "name": "associatedTokenProgram",
          "address": "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL"
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "amount",
          "type": "u64"
        },
        {
          "name": "mint",
          "type": "bool"
        }
      ]
    },
    {
      "name": "settle",
      "docs": [
        "Settle the market from its observation (or INVALID if none arrived in time)."
      ],
      "discriminator": [
        175,
        42,
        185,
        87,
        144,
        131,
        102,
        212
      ],
      "accounts": [
        {
          "name": "settler",
          "signer": true
        },
        {
          "name": "market",
          "writable": true
        },
        {
          "name": "collateralMint",
          "relations": [
            "market"
          ]
        },
        {
          "name": "escrow",
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  101,
                  115,
                  99,
                  114,
                  111,
                  119
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "bountyTo",
          "docs": [
            "Receives the keeper bounty: owned by the observer whose reading decided",
            "the market, or by the settler when the market settles INVALID for lack of one."
          ],
          "writable": true
        },
        {
          "name": "collateralProgram"
        },
        {
          "name": "webRecord",
          "docs": [
            "Web-proof markets with a posted claim: the claim's record."
          ],
          "optional": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  119,
                  101,
                  98,
                  112,
                  114,
                  111,
                  111,
                  102
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "priceReadings",
          "docs": [
            "Price markets with a posted reading: their readings."
          ],
          "optional": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  114,
                  101,
                  97,
                  100,
                  105,
                  110,
                  103,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        }
      ],
      "args": []
    },
    {
      "name": "slashWitness",
      "docs": [
        "Anyone may submit two contradictory statements a witness signed about the",
        "same fetch: the witness loses its stake (half to the reporter, half burned)."
      ],
      "discriminator": [
        3,
        36,
        172,
        26,
        255,
        83,
        15,
        51
      ],
      "accounts": [
        {
          "name": "reporter",
          "writable": true,
          "signer": true
        },
        {
          "name": "witness",
          "writable": true
        },
        {
          "name": "incinerator",
          "docs": [
            "nothing by reporting itself (and nobody profits from a slashing they arranged)."
          ],
          "writable": true,
          "address": "1nc1nerator11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "a",
          "type": {
            "defined": {
              "name": "webStatement"
            }
          }
        },
        {
          "name": "sigA",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        },
        {
          "name": "b",
          "type": {
            "defined": {
              "name": "webStatement"
            }
          }
        },
        {
          "name": "sigB",
          "type": {
            "array": [
              "u8",
              65
            ]
          }
        }
      ]
    },
    {
      "name": "tagMarket",
      "docs": [
        "The market's creator attaches 1–3 tags (lowercased; letters, digits and",
        "single hyphens; 1–24 characters each). Once only, in any status."
      ],
      "discriminator": [
        160,
        54,
        31,
        235,
        164,
        169,
        80,
        138
      ],
      "accounts": [
        {
          "name": "payer",
          "docs": [
            "Pays the tags account's rent; may be the creator."
          ],
          "writable": true,
          "signer": true
        },
        {
          "name": "creator",
          "signer": true
        },
        {
          "name": "market",
          "docs": [
            "Checked in place by `market_creator` (owner, discriminator, creator)",
            "instead of deserializing the whole market, which would cost most of",
            "the instruction's compute."
          ]
        },
        {
          "name": "tags",
          "docs": [
            "`init`: a market is tagged once, and its tags never change."
          ],
          "writable": true,
          "pda": {
            "seeds": [
              {
                "kind": "const",
                "value": [
                  116,
                  97,
                  103,
                  115
                ]
              },
              {
                "kind": "account",
                "path": "market"
              }
            ]
          }
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "tags",
          "type": {
            "vec": "string"
          }
        }
      ]
    },
    {
      "name": "updateWitness",
      "discriminator": [
        51,
        119,
        78,
        30,
        136,
        70,
        111,
        52
      ],
      "accounts": [
        {
          "name": "operator",
          "writable": true,
          "signer": true,
          "relations": [
            "witness"
          ]
        },
        {
          "name": "witness",
          "writable": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": [
        {
          "name": "name",
          "type": "string"
        },
        {
          "name": "endpoint",
          "type": "string"
        },
        {
          "name": "maxObligationSecs",
          "type": "u32"
        }
      ]
    },
    {
      "name": "withdrawStake",
      "discriminator": [
        153,
        8,
        22,
        138,
        105,
        176,
        87,
        66
      ],
      "accounts": [
        {
          "name": "operator",
          "writable": true,
          "signer": true,
          "relations": [
            "witness"
          ]
        },
        {
          "name": "witness",
          "writable": true
        },
        {
          "name": "systemProgram",
          "address": "11111111111111111111111111111111"
        }
      ],
      "args": []
    }
  ],
  "accounts": [
    {
      "name": "batch",
      "discriminator": [
        156,
        194,
        70,
        44,
        22,
        88,
        137,
        44
      ]
    },
    {
      "name": "market",
      "discriminator": [
        219,
        190,
        213,
        55,
        0,
        227,
        198,
        154
      ]
    },
    {
      "name": "marketTags",
      "discriminator": [
        220,
        175,
        74,
        138,
        242,
        187,
        125,
        99
      ]
    },
    {
      "name": "priceReadings",
      "discriminator": [
        46,
        51,
        238,
        156,
        233,
        184,
        227,
        17
      ]
    },
    {
      "name": "receipt",
      "discriminator": [
        39,
        154,
        73,
        106,
        80,
        102,
        145,
        153
      ]
    },
    {
      "name": "webProofRecord",
      "discriminator": [
        191,
        78,
        134,
        59,
        157,
        171,
        103,
        214
      ]
    },
    {
      "name": "webSource",
      "discriminator": [
        219,
        12,
        190,
        186,
        92,
        111,
        46,
        19
      ]
    },
    {
      "name": "witness",
      "discriminator": [
        104,
        26,
        157,
        218,
        145,
        21,
        83,
        28
      ]
    }
  ],
  "events": [
    {
      "name": "batchCleared",
      "discriminator": [
        8,
        207,
        38,
        149,
        136,
        1,
        85,
        160
      ]
    },
    {
      "name": "marketCreated",
      "discriminator": [
        88,
        184,
        130,
        231,
        226,
        84,
        6,
        58
      ]
    },
    {
      "name": "marketTagged",
      "discriminator": [
        158,
        173,
        32,
        127,
        107,
        21,
        232,
        43
      ]
    },
    {
      "name": "observed",
      "discriminator": [
        154,
        65,
        198,
        52,
        238,
        11,
        193,
        59
      ]
    },
    {
      "name": "openPriceRecorded",
      "discriminator": [
        202,
        90,
        226,
        59,
        47,
        209,
        22,
        251
      ]
    },
    {
      "name": "orderClaimed",
      "discriminator": [
        216,
        186,
        131,
        38,
        14,
        138,
        182,
        248
      ]
    },
    {
      "name": "orderPlaced",
      "discriminator": [
        96,
        130,
        204,
        234,
        169,
        219,
        216,
        227
      ]
    },
    {
      "name": "priceReadingPosted",
      "discriminator": [
        73,
        91,
        123,
        219,
        19,
        158,
        195,
        114
      ]
    },
    {
      "name": "redeemed",
      "discriminator": [
        14,
        29,
        183,
        71,
        31,
        165,
        107,
        38
      ]
    },
    {
      "name": "setsMinted",
      "discriminator": [
        200,
        249,
        118,
        195,
        108,
        39,
        148,
        104
      ]
    },
    {
      "name": "settled",
      "discriminator": [
        232,
        210,
        40,
        17,
        142,
        124,
        145,
        238
      ]
    },
    {
      "name": "sourceDisagreement",
      "discriminator": [
        171,
        37,
        223,
        93,
        35,
        247,
        212,
        139
      ]
    },
    {
      "name": "sourceReported",
      "discriminator": [
        15,
        197,
        155,
        114,
        252,
        18,
        137,
        68
      ]
    },
    {
      "name": "sourceRetraction",
      "discriminator": [
        186,
        184,
        40,
        141,
        6,
        202,
        180,
        122
      ]
    },
    {
      "name": "volumeChecked",
      "discriminator": [
        121,
        233,
        200,
        162,
        221,
        223,
        99,
        0
      ]
    },
    {
      "name": "webChallenged",
      "discriminator": [
        7,
        79,
        162,
        182,
        82,
        194,
        236,
        125
      ]
    },
    {
      "name": "webProven",
      "discriminator": [
        137,
        38,
        167,
        82,
        237,
        248,
        133,
        236
      ]
    },
    {
      "name": "witnessPaid",
      "discriminator": [
        44,
        103,
        127,
        225,
        9,
        129,
        150,
        174
      ]
    },
    {
      "name": "witnessRegistered",
      "discriminator": [
        13,
        70,
        140,
        62,
        80,
        5,
        238,
        94
      ]
    },
    {
      "name": "witnessSlashed",
      "discriminator": [
        44,
        128,
        242,
        115,
        152,
        63,
        138,
        85
      ]
    }
  ],
  "errors": [
    {
      "code": 6000,
      "name": "eventIdMismatch",
      "msg": "The event spec does not hash to this market's event id"
    },
    {
      "code": 6001,
      "name": "badCloseTime",
      "msg": "Close time must leave at least a minute of trading and be within 5 years"
    },
    {
      "code": 6002,
      "name": "liquidityTooSmall",
      "msg": "Liquidity parameter b is too small"
    },
    {
      "code": 6003,
      "name": "badOpeningPrice",
      "msg": "Opening price must be between 100 and 9900 basis points"
    },
    {
      "code": 6004,
      "name": "feeTooHigh",
      "msg": "Fee must be at most 700 basis points"
    },
    {
      "code": 6005,
      "name": "badBatchLength",
      "msg": "Batch length must be between 5 and 150 slots"
    },
    {
      "code": 6006,
      "name": "badRule",
      "msg": "Rule parameters are invalid"
    },
    {
      "code": 6007,
      "name": "tradingClosed",
      "msg": "Trading has closed for this market"
    },
    {
      "code": 6008,
      "name": "wrongBatch",
      "msg": "This is not the batch that is open for orders"
    },
    {
      "code": 6009,
      "name": "batchFull",
      "msg": "The batch is full; wait for the next one"
    },
    {
      "code": 6010,
      "name": "zeroAmount",
      "msg": "Order size must be positive"
    },
    {
      "code": 6011,
      "name": "batchStillOpen",
      "msg": "The batch is still collecting orders"
    },
    {
      "code": 6012,
      "name": "clearOutOfOrder",
      "msg": "Batches must be cleared in order"
    },
    {
      "code": 6013,
      "name": "alreadyCleared",
      "msg": "The batch was already cleared"
    },
    {
      "code": 6014,
      "name": "limitNotMet",
      "msg": "An included order's limit is not met at the clearing price"
    },
    {
      "code": 6015,
      "name": "badExclusion",
      "msg": "Only the orders with the strictest limits may be left out of a batch"
    },
    {
      "code": 6016,
      "name": "insolvent",
      "msg": "The market would not be able to pay every winning share"
    },
    {
      "code": 6017,
      "name": "notCleared",
      "msg": "The batch has not been cleared yet"
    },
    {
      "code": 6018,
      "name": "alreadyClaimed",
      "msg": "This order was already claimed"
    },
    {
      "code": 6019,
      "name": "wrongOwner",
      "msg": "Account does not belong to the order's owner"
    },
    {
      "code": 6020,
      "name": "claimsOutstanding",
      "msg": "Not every order has been claimed"
    },
    {
      "code": 6021,
      "name": "notClosed",
      "msg": "The market has not closed yet"
    },
    {
      "code": 6022,
      "name": "wrongRule",
      "msg": "This rule is settled by a different instruction"
    },
    {
      "code": 6023,
      "name": "badPriceUpdate",
      "msg": "Not a verified Pyth price update"
    },
    {
      "code": 6024,
      "name": "wrongFeed",
      "msg": "Price update is for a different feed"
    },
    {
      "code": 6025,
      "name": "wrongExponent",
      "msg": "Price update exponent does not match the rule"
    },
    {
      "code": 6026,
      "name": "publishedBeforeClose",
      "msg": "Price update was published before close"
    },
    {
      "code": 6027,
      "name": "publishedTooLate",
      "msg": "Price update was published after the observation window"
    },
    {
      "code": 6028,
      "name": "confidenceTooWide",
      "msg": "Price confidence interval is too wide"
    },
    {
      "code": 6029,
      "name": "notEarlier",
      "msg": "An observation published earlier (or at the same time) already exists"
    },
    {
      "code": 6030,
      "name": "wrongObservedAccount",
      "msg": "Observed account does not match the rule"
    },
    {
      "code": 6031,
      "name": "notTokenAccount",
      "msg": "Observed account is not an SPL token account or mint"
    },
    {
      "code": 6032,
      "name": "alreadySettled",
      "msg": "The market is already settled"
    },
    {
      "code": 6033,
      "name": "notSettled",
      "msg": "The market is not settled yet"
    },
    {
      "code": 6034,
      "name": "challengeWindowOpen",
      "msg": "The challenge window is still open"
    },
    {
      "code": 6035,
      "name": "nothingToSettle",
      "msg": "There is no observation yet, and the observation window has not passed"
    },
    {
      "code": 6036,
      "name": "batchesOutstanding",
      "msg": "Every batch must be cleared before settlement"
    },
    {
      "code": 6037,
      "name": "notCreator",
      "msg": "Only the market creator may do this"
    },
    {
      "code": 6038,
      "name": "insufficientTokens",
      "msg": "Not enough tokens"
    },
    {
      "code": 6039,
      "name": "overflow",
      "msg": "Arithmetic overflow"
    },
    {
      "code": 6040,
      "name": "wrongPhase",
      "msg": "Wrong phase for this action"
    },
    {
      "code": 6041,
      "name": "bondTooSmall",
      "msg": "Bond is too small"
    },
    {
      "code": 6042,
      "name": "badReveal",
      "msg": "The vote does not match its commitment"
    },
    {
      "code": 6043,
      "name": "badOutcome",
      "msg": "Invalid outcome"
    },
    {
      "code": 6044,
      "name": "securityBudgetFull",
      "msg": "The market's security budget is full"
    },
    {
      "code": 6045,
      "name": "nothingToClaim",
      "msg": "Nothing to claim"
    },
    {
      "code": 6046,
      "name": "observationNotAlone",
      "msg": "An observation of on-chain state must be alone in its transaction"
    },
    {
      "code": 6047,
      "name": "unsupportedCollateral",
      "msg": "Collateral must be a classic SPL token mint"
    },
    {
      "code": 6048,
      "name": "badSignature",
      "msg": "A witness signature is malformed or does not verify"
    },
    {
      "code": 6049,
      "name": "witnessInactive",
      "msg": "This witness is not registered, is unbonding, or was slashed"
    },
    {
      "code": 6050,
      "name": "statementMismatch",
      "msg": "The statement does not match the market's rule"
    },
    {
      "code": 6051,
      "name": "checkDidNotHold",
      "msg": "The statement's check did not hold"
    },
    {
      "code": 6052,
      "name": "statementTooOld",
      "msg": "The statement was fetched outside the allowed window"
    },
    {
      "code": 6053,
      "name": "notEnoughWitnesses",
      "msg": "Not enough distinct listed witnesses signed"
    },
    {
      "code": 6054,
      "name": "noEquivocation",
      "msg": "The two statements do not contradict each other"
    },
    {
      "code": 6055,
      "name": "stakeLocked",
      "msg": "The stake is still locked"
    },
    {
      "code": 6056,
      "name": "questionsRetired",
      "msg": "Questions decided by votes are retired; use a web-proof market"
    },
    {
      "code": 6057,
      "name": "witnessHorizon",
      "msg": "a listed witness doesn't take obligations that far ahead"
    },
    {
      "code": 6058,
      "name": "orderFeeTooLow",
      "msg": "order fee is below the minimum"
    },
    {
      "code": 6059,
      "name": "tokenStateRetired",
      "msg": "token supply and balance markets are retired: a bundle can stage the value around the reading"
    },
    {
      "code": 6060,
      "name": "badLimit",
      "msg": "a buy limit can't exceed what the shares could cost"
    },
    {
      "code": 6061,
      "name": "orderTooLarge",
      "msg": "an order can be at most 1,000,000,000 base units of shares; split bigger trades"
    },
    {
      "code": 6062,
      "name": "tooManyDecimals",
      "msg": "collateral with more than 6 decimals isn't supported"
    },
    {
      "code": 6063,
      "name": "volumeNotChecked",
      "msg": "a price market opens only after witnesses show the token's daily volume meets the minimum, recently"
    },
    {
      "code": 6064,
      "name": "priceMismatch",
      "msg": "the token's witnessed price doesn't agree with the Pyth feed"
    },
    {
      "code": 6065,
      "name": "openPriceMissing",
      "msg": "a price market opens only with a fresh verified opening price"
    },
    {
      "code": 6066,
      "name": "feedNotForMint",
      "msg": "price markets list only feeds whose token the program knows; this feed isn't paired with that mint"
    },
    {
      "code": 6067,
      "name": "badReadingSlot",
      "msg": "no such reading time: price markets take readings at close, +30 s and +60 s"
    },
    {
      "code": 6068,
      "name": "notChallengeable",
      "msg": "a before-deadline YES can't be challenged: its readings already show the condition held at that moment"
    },
    {
      "code": 6069,
      "name": "badTagCount",
      "msg": "a market takes 1 to 3 tags"
    },
    {
      "code": 6070,
      "name": "badTagLength",
      "msg": "a tag is 1 to 24 characters"
    },
    {
      "code": 6071,
      "name": "badTagCharacter",
      "msg": "a tag uses only letters, digits and hyphens"
    },
    {
      "code": 6072,
      "name": "badTagHyphen",
      "msg": "a tag can't start or end with a hyphen or have two in a row"
    },
    {
      "code": 6073,
      "name": "duplicateTag",
      "msg": "the same tag appears twice (tags are case-insensitive)"
    },
    {
      "code": 6074,
      "name": "stakePriceStale",
      "msg": "a web market opens with a SOL/USD price published in the last 10 minutes, to value its witnesses' stake"
    },
    {
      "code": 6075,
      "name": "stakeAccountsMissing",
      "msg": "a web market opens with the SOL/USD price account and its listed witnesses, in order"
    },
    {
      "code": 6076,
      "name": "stakeQuorumMissing",
      "msg": "fewer of the listed witnesses can attest than the market needs to settle"
    },
    {
      "code": 6077,
      "name": "stakeTooSmall",
      "msg": "the listed witnesses' stake is too small for this market's liquidity: at 20 times their stake it couldn't take a single order"
    },
    {
      "code": 6078,
      "name": "evidenceTooOldWhileTrading",
      "msg": "readings from while trading could still happen must be posted within 30 seconds of being fetched; fetch them again and post right away"
    },
    {
      "code": 6079,
      "name": "batchWaitingForEvidenceWindow",
      "msg": "this batch fills 30 seconds after its last order, so any evidence of the result fetched before then can still refund it; try again shortly"
    }
  ],
  "types": [
    {
      "name": "batch",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "id",
            "type": "u64"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "openedBy",
            "type": "pubkey"
          },
          {
            "name": "openSlot",
            "type": "u64"
          },
          {
            "name": "closeSlot",
            "type": "u64"
          },
          {
            "name": "status",
            "type": "u8"
          },
          {
            "name": "clearedSlot",
            "type": "u64"
          },
          {
            "name": "clearedBy",
            "type": "pubkey"
          },
          {
            "name": "priceYesE12",
            "docs": [
              "Price paid per YES / NO share in this batch, scaled by 1e12 (0 if the group was empty)."
            ],
            "type": "u64"
          },
          {
            "name": "priceNoE12",
            "type": "u64"
          },
          {
            "name": "claimed",
            "type": "u8"
          },
          {
            "name": "orders",
            "type": {
              "vec": {
                "defined": {
                  "name": "order"
                }
              }
            }
          },
          {
            "name": "orderFees",
            "docs": [
              "Placement fees paid into escrow by this batch's orders; burned when the",
              "batch clears (filled or not), so nobody, the creator included, gets",
              "them back."
            ],
            "type": "u64"
          },
          {
            "name": "lastOrderTs",
            "docs": [
              "Unix time of the latest order placed in this batch."
            ],
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "batchCleared",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "batch",
            "type": "pubkey"
          },
          {
            "name": "batchId",
            "type": "u64"
          },
          {
            "name": "filled",
            "type": "u8"
          },
          {
            "name": "excluded",
            "type": "u8"
          },
          {
            "name": "netYes",
            "type": "i128"
          },
          {
            "name": "netNo",
            "type": "i128"
          },
          {
            "name": "priceYesE12",
            "type": "u64"
          },
          {
            "name": "priceNoE12",
            "type": "u64"
          },
          {
            "name": "marginalYesE12",
            "type": "u64"
          },
          {
            "name": "volume",
            "type": "u64"
          },
          {
            "name": "fees",
            "type": "u64"
          },
          {
            "name": "keeper",
            "type": "pubkey"
          },
          {
            "name": "keeperReward",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "cmp",
      "docs": [
        "Comparison used by every machine-checkable rule: `observed <cmp> threshold`."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "gte"
          },
          {
            "name": "gt"
          },
          {
            "name": "lte"
          },
          {
            "name": "lt"
          },
          {
            "name": "eq"
          },
          {
            "name": "ne"
          }
        ]
      }
    },
    {
      "name": "eventSpec",
      "docs": [
        "The part of a market that defines *what is being predicted*. Its hash is the",
        "event id: two markets on the same event share it, whoever created them."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "version",
            "type": "u8"
          },
          {
            "name": "rule",
            "type": {
              "defined": {
                "name": "rule"
              }
            }
          },
          {
            "name": "closeTs",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "jsonGuard",
      "docs": [
        "A precondition for a JSON page to count as evidence."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "select",
            "type": {
              "defined": {
                "name": "jsonSelect"
              }
            }
          },
          {
            "name": "value",
            "docs": [
              "A JSON literal the selected value must equal."
            ],
            "type": "string"
          }
        ]
      }
    },
    {
      "name": "jsonSelect",
      "docs": [
        "How a JSON check picks the value it tests."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "pointer",
            "fields": [
              {
                "name": "pointer",
                "type": "string"
              }
            ]
          },
          {
            "name": "find",
            "fields": [
              {
                "name": "array",
                "type": "string"
              },
              {
                "name": "key",
                "type": "string"
              },
              {
                "name": "keyValue",
                "type": "string"
              },
              {
                "name": "field",
                "type": "string"
              }
            ]
          }
        ]
      }
    },
    {
      "name": "jsonTest",
      "docs": [
        "How a JSON check tests the value it picked."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "equals",
            "fields": [
              {
                "name": "value",
                "type": "string"
              }
            ]
          },
          {
            "name": "floor",
            "fields": [
              {
                "name": "cmp",
                "type": {
                  "defined": {
                    "name": "cmp"
                  }
                }
              },
              {
                "name": "value",
                "type": "i64"
              }
            ]
          },
          {
            "name": "number",
            "fields": [
              {
                "name": "cmp",
                "type": {
                  "defined": {
                    "name": "cmp"
                  }
                }
              },
              {
                "name": "value",
                "type": "i64"
              },
              {
                "name": "decimals",
                "type": "u8"
              },
              {
                "name": "allowString",
                "docs": [
                  "Also accept a JSON string holding a plain decimal (\"12.50\")."
                ],
                "type": "bool"
              }
            ]
          }
        ]
      }
    },
    {
      "name": "market",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "version",
            "type": "u8"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "eventId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "creator",
            "type": "pubkey"
          },
          {
            "name": "rule",
            "type": {
              "defined": {
                "name": "rule"
              }
            }
          },
          {
            "name": "closeTs",
            "type": "i64"
          },
          {
            "name": "createdTs",
            "type": "i64"
          },
          {
            "name": "createdSlot",
            "type": "u64"
          },
          {
            "name": "opened",
            "type": "bool"
          },
          {
            "name": "collateralMint",
            "type": "pubkey"
          },
          {
            "name": "collateralDecimals",
            "type": "u8"
          },
          {
            "name": "collateralProgram",
            "type": "pubkey"
          },
          {
            "name": "yesMint",
            "type": "pubkey"
          },
          {
            "name": "noMint",
            "type": "pubkey"
          },
          {
            "name": "b",
            "type": "u64"
          },
          {
            "name": "qYes",
            "type": "i128"
          },
          {
            "name": "qNo",
            "type": "i128"
          },
          {
            "name": "subsidy",
            "type": "u64"
          },
          {
            "name": "initialPriceBps",
            "type": "u16"
          },
          {
            "name": "pendingYes",
            "docs": [
              "Shares owed to cleared buyers that have not been minted to them yet."
            ],
            "type": "u64"
          },
          {
            "name": "pendingNo",
            "type": "u64"
          },
          {
            "name": "feeBps",
            "type": "u16"
          },
          {
            "name": "batchSlots",
            "type": "u16"
          },
          {
            "name": "challengeSlots",
            "type": "u32"
          },
          {
            "name": "keeperBounty",
            "type": "u64"
          },
          {
            "name": "maxVault",
            "type": "u64"
          },
          {
            "name": "escrowReserved",
            "docs": [
              "Collateral in the escrow account that belongs to nobody's order",
              "(bounty, bonds, vote stakes). Order escrow is tracked per batch."
            ],
            "type": "u64"
          },
          {
            "name": "escrowedBuys",
            "docs": [
              "Buy limits escrowed in batches that have not been cleared yet."
            ],
            "type": "u64"
          },
          {
            "name": "nextBatchId",
            "type": "u64"
          },
          {
            "name": "openBatchCloseSlot",
            "type": "u64"
          },
          {
            "name": "openBatchLive",
            "type": "bool"
          },
          {
            "name": "nextToClear",
            "type": "u64"
          },
          {
            "name": "status",
            "type": "u8"
          },
          {
            "name": "outcome",
            "type": "u8"
          },
          {
            "name": "hasObservation",
            "type": "bool"
          },
          {
            "name": "obsValue",
            "type": "i128"
          },
          {
            "name": "obsPublishTime",
            "type": "i64"
          },
          {
            "name": "obsSlot",
            "type": "u64"
          },
          {
            "name": "obsBy",
            "type": "pubkey"
          },
          {
            "name": "challengeEndSlot",
            "type": "u64"
          },
          {
            "name": "settledSlot",
            "type": "u64"
          },
          {
            "name": "disputeRound",
            "type": "u8"
          },
          {
            "name": "proposedOutcome",
            "type": "u8"
          },
          {
            "name": "currentBond",
            "type": "u64"
          },
          {
            "name": "voteCommitEndSlot",
            "type": "u64"
          },
          {
            "name": "voteRevealEndSlot",
            "type": "u64"
          },
          {
            "name": "votes",
            "type": {
              "array": [
                "u64",
                4
              ]
            }
          },
          {
            "name": "totalStake",
            "type": "u64"
          },
          {
            "name": "bondTotals",
            "docs": [
              "Bonds posted on each outcome (indexed by outcome::*)."
            ],
            "type": {
              "array": [
                "u64",
                4
              ]
            }
          },
          {
            "name": "tied",
            "docs": [
              "The vote ended in a tie for first place: every stake and bond is returned."
            ],
            "type": "bool"
          },
          {
            "name": "volume",
            "type": "u64"
          },
          {
            "name": "trades",
            "type": "u64"
          },
          {
            "name": "witnessFee",
            "type": "u64"
          },
          {
            "name": "witnessBudget",
            "docs": [
              "Witness payments not yet made."
            ],
            "type": "u64"
          },
          {
            "name": "clearReward",
            "type": "u64"
          },
          {
            "name": "clearBudget",
            "docs": [
              "Clearing rewards not yet paid."
            ],
            "type": "u64"
          },
          {
            "name": "orderFee",
            "type": "u64"
          },
          {
            "name": "obsFirstFetched",
            "docs": [
              "Web markets: the earliest fetch time among the posted evidence's",
              "readings. Orders placed at or after it are refunded."
            ],
            "type": "i64"
          },
          {
            "name": "volumeCheckedTs",
            "docs": [
              "Price markets: when witnesses showed the mint's daily volume meets the",
              "minimum (0 = not yet)."
            ],
            "type": "i64"
          },
          {
            "name": "openPrice",
            "docs": [
              "Price markets: the verified Pyth price recorded at opening (feed",
              "exponent) and its publish time (0 = not yet)."
            ],
            "type": "i64"
          },
          {
            "name": "openPublishTime",
            "type": "i64"
          },
          {
            "name": "vaultTracked",
            "docs": [
              "Version 2 markets: collateral the vault took in through the market's",
              "own instructions (opening subsidy, cleared batches, complete sets), so",
              "a transfer straight into the vault can't use up the vault cap."
            ],
            "type": "u64"
          },
          {
            "name": "priceAvgPpm",
            "docs": [
              "The YES price averaged over time up to the end of trading (parts per",
              "million; see `invalid`), and the moment it was last brought up to date.",
              "0 = a market opened before the average existed: INVALID pays half."
            ],
            "type": "u32"
          },
          {
            "name": "priceAvgTs",
            "type": "i64"
          },
          {
            "name": "invalidYesPpm",
            "docs": [
              "Settled INVALID: what each YES token pays (parts per million; each NO",
              "token pays the rest). Read through `invalid_yes_ppm()`."
            ],
            "type": "u32"
          },
          {
            "name": "tradingEndTs",
            "docs": [
              "When trading stops, if the creator set it earlier than close (0 = at",
              "close, as for every market before this field). Only trading moves:",
              "readings, evidence windows, grace periods and settlement stay keyed",
              "on `close_ts`. Set before opening (`set_trading_end`); see `trading_end`."
            ],
            "type": "i64"
          },
          {
            "name": "quorumStake",
            "docs": [
              "Web-proof markets: the combined stake (lamports) of the `threshold`",
              "lowest-staked listed witnesses that could attest when the market",
              "opened, the cheapest quorum to corrupt (0 for other markets and",
              "markets opened before the cap)."
            ],
            "type": "u64"
          },
          {
            "name": "stakeCap",
            "docs": [
              "The most collateral the market may hold because of that stake:",
              "`stake_cap::STAKE_CAP_MULTIPLE` × the quorum's stake in dollars, at",
              "$1 a collateral unit (0 = no stake cap). `max_vault` was clamped to it",
              "at opening. An honesty device, not insurance."
            ],
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "marketCreated",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "eventId",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "creator",
            "type": "pubkey"
          },
          {
            "name": "closeTs",
            "type": "i64"
          },
          {
            "name": "b",
            "type": "u64"
          },
          {
            "name": "subsidy",
            "type": "u64"
          },
          {
            "name": "initialPriceBps",
            "type": "u16"
          }
        ]
      }
    },
    {
      "name": "marketParams",
      "docs": [
        "Market parameters chosen by the creator (not part of the event id)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "b",
            "docs": [
              "LMSR liquidity parameter in collateral base units."
            ],
            "type": "u64"
          },
          {
            "name": "initialPriceBps",
            "docs": [
              "Opening YES price in basis points (100..=9900)."
            ],
            "type": "u16"
          },
          {
            "name": "feeBps",
            "docs": [
              "Trading fee rate in basis points, prediction-market style: a fill of",
              "`shares` at price p pays rate × shares × p × (1 − p) (0..=700; 200 = 0.02).",
              "It goes to the market's liquidity provider (the creator, who funds the",
              "subsidy), less the keeper's share."
            ],
            "type": "u16"
          },
          {
            "name": "batchSlots",
            "docs": [
              "Slots each batch collects orders for before it can be cleared (5..=150)."
            ],
            "type": "u16"
          },
          {
            "name": "challengeSlots",
            "docs": [
              "Slots after an observation during which an earlier reading can replace it."
            ],
            "type": "u32"
          },
          {
            "name": "keeperBounty",
            "docs": [
              "Paid to whoever posts the deciding observation, at settlement."
            ],
            "type": "u64"
          },
          {
            "name": "maxVault",
            "docs": [
              "The most collateral the vault may hold (a risk budget); 0 = no cap."
            ],
            "type": "u64"
          },
          {
            "name": "witnessFee",
            "docs": [
              "Web-proof markets: paid once to each listed witness for a timely",
              "signed reading of any result (including failures), from a budget of",
              "n × witness_fee the creator funds at opening."
            ],
            "type": "u64"
          },
          {
            "name": "clearReward",
            "docs": [
              "Paid to whoever clears a batch with at least one fill, from a reserve",
              "the creator funds at opening, until the reserve runs out."
            ],
            "type": "u64"
          },
          {
            "name": "clearReserve",
            "type": "u64"
          },
          {
            "name": "orderFee",
            "docs": [
              "Non-refundable fee every order pays when placed, burned at clearing,",
              "so filling a batch with orders that can't fill isn't free (for the",
              "creator either)."
            ],
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "marketTagged",
      "docs": [
        "A market's creator attached its tags (once; they can't change)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "tags",
            "type": {
              "vec": "string"
            }
          }
        ]
      }
    },
    {
      "name": "marketTags",
      "docs": [
        "A market's tags, set once by its creator (`tag_market`). Every slot sits at",
        "a fixed offset, so anyone can find a tag's markets with a memcmp filter on",
        "`[len, bytes…]` at `MarketTags::slot_offset(i)` for i = 0, 1, 2.",
        "",
        "Layout (116 bytes): discriminator 0..8, market 8..40, slot i at 40 + 25·i",
        "(length byte, then 24 bytes), bump at 115."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "tags",
            "type": {
              "array": [
                {
                  "defined": {
                    "name": "tagSlot"
                  }
                },
                3
              ]
            }
          },
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "observed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "value",
            "type": "i128"
          },
          {
            "name": "publishTime",
            "type": "i64"
          },
          {
            "name": "by",
            "type": "pubkey"
          },
          {
            "name": "challengeEndSlot",
            "type": "u64"
          },
          {
            "name": "replaced",
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "openPriceRecorded",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "price",
            "type": "i64"
          },
          {
            "name": "publishTime",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "order",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "owner",
            "type": "pubkey"
          },
          {
            "name": "side",
            "docs": [
              "side::YES or side::NO"
            ],
            "type": "u8"
          },
          {
            "name": "isBuy",
            "type": "bool"
          },
          {
            "name": "shares",
            "type": "u64"
          },
          {
            "name": "limit",
            "docs": [
              "Buy: the most collateral this order may spend, fee included (this amount is escrowed).",
              "Sell: the least collateral this order must receive, after the fee."
            ],
            "type": "u64"
          },
          {
            "name": "state",
            "type": "u8"
          },
          {
            "name": "amount",
            "docs": [
              "After clearing: collateral paid (buy) or received before fee (sell)."
            ],
            "type": "u64"
          },
          {
            "name": "fee",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "orderClaimed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "batchId",
            "type": "u64"
          },
          {
            "name": "index",
            "type": "u8"
          },
          {
            "name": "owner",
            "type": "pubkey"
          },
          {
            "name": "state",
            "docs": [
              "order_state::FILLED or EXCLUDED before this claim."
            ],
            "type": "u8"
          },
          {
            "name": "side",
            "type": "u8"
          },
          {
            "name": "isBuy",
            "type": "bool"
          },
          {
            "name": "shares",
            "type": "u64"
          },
          {
            "name": "filledAmount",
            "docs": [
              "Collateral the order paid (buy) or received before fee (sell); 0 if left out."
            ],
            "type": "u64"
          },
          {
            "name": "paidOut",
            "docs": [
              "Collateral sent to the owner by this claim (refund or proceeds)."
            ],
            "type": "u64"
          },
          {
            "name": "fee",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "orderPlaced",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "batch",
            "type": "pubkey"
          },
          {
            "name": "batchId",
            "type": "u64"
          },
          {
            "name": "index",
            "type": "u8"
          },
          {
            "name": "owner",
            "type": "pubkey"
          },
          {
            "name": "side",
            "type": "u8"
          },
          {
            "name": "isBuy",
            "type": "bool"
          },
          {
            "name": "shares",
            "type": "u64"
          },
          {
            "name": "limit",
            "type": "u64"
          },
          {
            "name": "closeSlot",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "priceAnchor",
      "docs": [
        "One reading time of a price market: the feed's first update at or after",
        "`close_ts + i * PRICE_SPACING_SECS`."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "posted",
            "type": "bool"
          },
          {
            "name": "canonical",
            "docs": [
              "The update's previous publish time is before this reading time, so it is",
              "the feed's first update at or after it: no earlier one can replace it."
            ],
            "type": "bool"
          },
          {
            "name": "price",
            "type": "i64"
          },
          {
            "name": "publishTime",
            "type": "i64"
          },
          {
            "name": "endSlot",
            "docs": [
              "Until this slot an earlier update may replace the reading; set once,",
              "when the first reading for this time is posted (never restarts), or to",
              "the posting slot for a canonical update."
            ],
            "type": "u64"
          },
          {
            "name": "by",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "priceReadingPosted",
      "docs": [
        "One of a price market's three readings (close, +30 s, +60 s) was posted."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "slotIndex",
            "type": "u8"
          },
          {
            "name": "price",
            "type": "i64"
          },
          {
            "name": "publishTime",
            "type": "i64"
          },
          {
            "name": "canonical",
            "type": "bool"
          },
          {
            "name": "by",
            "type": "pubkey"
          },
          {
            "name": "endSlot",
            "type": "u64"
          },
          {
            "name": "replaced",
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "priceReadings",
      "docs": [
        "A price market's readings, one per reading time (seeds: \"readings\", market)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "anchors",
            "type": {
              "array": [
                {
                  "defined": {
                    "name": "priceAnchor"
                  }
                },
                3
              ]
            }
          }
        ]
      }
    },
    {
      "name": "priceTest",
      "docs": [
        "What a price market asks about the closing price."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "level",
            "fields": [
              {
                "name": "cmp",
                "type": {
                  "defined": {
                    "name": "cmp"
                  }
                }
              },
              {
                "name": "level",
                "type": "i64"
              }
            ]
          },
          {
            "name": "move",
            "fields": [
              {
                "name": "bps",
                "type": "i32"
              }
            ]
          },
          {
            "name": "range",
            "fields": [
              {
                "name": "low",
                "type": "i64"
              },
              {
                "name": "high",
                "type": "i64"
              }
            ]
          }
        ]
      }
    },
    {
      "name": "receipt",
      "docs": [
        "Marks a piece of evidence as already counted (one account per statement)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "bump",
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "redeemed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "owner",
            "type": "pubkey"
          },
          {
            "name": "yes",
            "type": "u64"
          },
          {
            "name": "no",
            "type": "u64"
          },
          {
            "name": "paid",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "rule",
      "docs": [
        "How a market's outcome is decided. Fixed when the market is created and",
        "part of its event id, so it can never change after anyone has traded."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "pythPrice",
            "fields": [
              {
                "name": "feedId",
                "type": {
                  "array": [
                    "u8",
                    32
                  ]
                }
              },
              {
                "name": "expo",
                "type": "i32"
              },
              {
                "name": "mint",
                "type": "pubkey"
              },
              {
                "name": "test",
                "type": {
                  "defined": {
                    "name": "priceTest"
                  }
                }
              },
              {
                "name": "maxConfBps",
                "type": "u16"
              },
              {
                "name": "maxDelaySecs",
                "type": "u32"
              },
              {
                "name": "witnesses",
                "type": {
                  "vec": {
                    "array": [
                      "u8",
                      20
                    ]
                  }
                }
              },
              {
                "name": "threshold",
                "type": "u8"
              }
            ]
          },
          {
            "name": "tokenSupply",
            "fields": [
              {
                "name": "mint",
                "type": "pubkey"
              },
              {
                "name": "cmp",
                "type": {
                  "defined": {
                    "name": "cmp"
                  }
                }
              },
              {
                "name": "threshold",
                "type": "u64"
              }
            ]
          },
          {
            "name": "tokenBalance",
            "fields": [
              {
                "name": "account",
                "type": "pubkey"
              },
              {
                "name": "cmp",
                "type": {
                  "defined": {
                    "name": "cmp"
                  }
                }
              },
              {
                "name": "threshold",
                "type": "u64"
              }
            ]
          },
          {
            "name": "question",
            "fields": [
              {
                "name": "text",
                "type": "string"
              },
              {
                "name": "source",
                "type": "string"
              },
              {
                "name": "proposalBond",
                "type": "u64"
              }
            ]
          },
          {
            "name": "webProof",
            "fields": [
              {
                "name": "sources",
                "docs": [
                  "The public sources the witnesses read, each with its own check",
                  "(1–3). Who vouches that they are independent is the creator; the",
                  "market shows all of them."
                ],
                "type": {
                  "vec": {
                    "defined": {
                      "name": "sourceSpec"
                    }
                  }
                }
              },
              {
                "name": "sourcesNeeded",
                "docs": [
                  "How many listed sources must each show the claimed result (with",
                  "n − f readings each): 1 = any one source (another can stand in when",
                  "one is down), all = every source agrees. Any listed source showing",
                  "the opposite (f + 1 readings in the challenge window; see",
                  "`instructions::web::challenge_window`) voids the claim."
                ],
                "type": "u8"
              },
              {
                "name": "witnesses",
                "docs": [
                  "Ethereum-style secp256k1 addresses of registered witnesses."
                ],
                "type": {
                  "vec": {
                    "array": [
                      "u8",
                      20
                    ]
                  }
                }
              },
              {
                "name": "threshold",
                "type": "u8"
              },
              {
                "name": "maxAgeSecs",
                "type": "u32"
              },
              {
                "name": "graceSecs",
                "docs": [
                  "After close, how long readable evidence may still be posted before",
                  "the market settles INVALID (e.g. the source was down)."
                ],
                "type": "u32"
              },
              {
                "name": "mode",
                "docs": [
                  "What the check describes: a final record, or something that must",
                  "happen before close."
                ],
                "type": {
                  "defined": {
                    "name": "webMode"
                  }
                }
              },
              {
                "name": "observeAfter",
                "docs": [
                  "Readings fetched before this unix time never count (e.g. a game's",
                  "scheduled end): a guard can't pass before the event could be final.",
                  "0 = from creation."
                ],
                "type": "i64"
              }
            ]
          }
        ]
      }
    },
    {
      "name": "setsMinted",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "owner",
            "type": "pubkey"
          },
          {
            "name": "amount",
            "type": "u64"
          },
          {
            "name": "minted",
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "settled",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "outcome",
            "type": "u8"
          },
          {
            "name": "value",
            "type": "i128"
          },
          {
            "name": "settledBy",
            "type": "pubkey"
          },
          {
            "name": "bountyTo",
            "type": "pubkey"
          },
          {
            "name": "bounty",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "sighting",
      "docs": [
        "One witness's own fetch, as submitted with evidence. With the market's URL",
        "and check, it rebuilds the exact statement that witness signed. Each",
        "witness reports the value it saw (a live number may differ between",
        "fetches); only the result has to agree."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "fetchedAt",
            "type": "i64"
          },
          {
            "name": "httpStatus",
            "type": "u16"
          },
          {
            "name": "contentSha256",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "extracted",
            "type": "string"
          },
          {
            "name": "signature",
            "type": {
              "array": [
                "u8",
                65
              ]
            }
          }
        ]
      }
    },
    {
      "name": "sourceDisagreement",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "source",
            "type": "pubkey"
          },
          {
            "name": "host",
            "type": "string"
          },
          {
            "name": "witnessA",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "witnessB",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          }
        ]
      }
    },
    {
      "name": "sourceEvidence",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "source",
            "docs": [
              "Index into the rule's `sources`."
            ],
            "type": "u8"
          },
          {
            "name": "sightings",
            "type": {
              "vec": {
                "defined": {
                  "name": "witnessSighting"
                }
              }
            }
          }
        ]
      }
    },
    {
      "name": "sourceReported",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "source",
            "type": "pubkey"
          },
          {
            "name": "host",
            "type": "string"
          },
          {
            "name": "witness",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "result",
            "type": "u8"
          },
          {
            "name": "fetchedAt",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "sourceRetraction",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "source",
            "type": "pubkey"
          },
          {
            "name": "host",
            "type": "string"
          },
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "witness",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          }
        ]
      }
    },
    {
      "name": "sourceSpec",
      "docs": [
        "One public source a web market reads: where, and what is checked there."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "url",
            "type": "string"
          },
          {
            "name": "check",
            "type": {
              "defined": {
                "name": "webCheck"
              }
            }
          }
        ]
      }
    },
    {
      "name": "tagSlot",
      "docs": [
        "One tag slot: the tag's length, then its bytes zero-padded to 24. An",
        "empty slot has length 0."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "len",
            "type": "u8"
          },
          {
            "name": "bytes",
            "type": {
              "array": [
                "u8",
                24
              ]
            }
          }
        ]
      }
    },
    {
      "name": "volumeChecked",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "mint",
            "type": "pubkey"
          },
          {
            "name": "checkedTs",
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "webChallenged",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "challenger",
            "type": "pubkey"
          }
        ]
      }
    },
    {
      "name": "webCheck",
      "docs": [
        "What a witness checks in the fetched page. Deterministic: the same bytes",
        "always give the same answer (check spec v1, implemented once in the SDK)."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "textContains",
            "fields": [
              {
                "name": "text",
                "type": "string"
              },
              {
                "name": "marker",
                "docs": [
                  "Text that must be on the page for it to count at all (e.g. the",
                  "site's own heading), so an error or bot-check page is unreadable",
                  "rather than \"the text isn't there\"."
                ],
                "type": "string"
              },
              {
                "name": "visible",
                "type": "bool"
              },
              {
                "name": "caseInsensitive",
                "type": "bool"
              }
            ]
          },
          {
            "name": "json",
            "fields": [
              {
                "name": "guard",
                "type": {
                  "option": {
                    "defined": {
                      "name": "jsonGuard"
                    }
                  }
                }
              },
              {
                "name": "select",
                "type": {
                  "defined": {
                    "name": "jsonSelect"
                  }
                }
              },
              {
                "name": "test",
                "type": {
                  "defined": {
                    "name": "jsonTest"
                  }
                }
              }
            ]
          }
        ]
      }
    },
    {
      "name": "webMode",
      "docs": [
        "How a web-proof market reads its source over time."
      ],
      "type": {
        "kind": "enum",
        "variants": [
          {
            "name": "finalResult"
          },
          {
            "name": "beforeDeadline"
          }
        ]
      }
    },
    {
      "name": "webProofRecord",
      "docs": [
        "The proof that settled a web-proof market, kept on-chain for anyone to check."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "claim",
            "docs": [
              "web_result::HOLDS (claims YES) or web_result::DOES_NOT_HOLD (claims NO)."
            ],
            "type": "u8"
          },
          {
            "name": "evidence",
            "docs": [
              "Evidence per source, in the order posted (each n − f readings of `claim`)."
            ],
            "type": {
              "vec": {
                "defined": {
                  "name": "sourceEvidence"
                }
              }
            }
          },
          {
            "name": "complete",
            "docs": [
              "Enough sources (`sources_needed`) have shown the claim; the challenge",
              "window runs from then."
            ],
            "type": "bool"
          },
          {
            "name": "postedBy",
            "type": "pubkey"
          },
          {
            "name": "postedSlot",
            "type": "u64"
          },
          {
            "name": "postedTs",
            "type": "i64"
          },
          {
            "name": "challenged",
            "docs": [
              "f + 1 listed witnesses saw the opposite when it matters (see",
              "`web::challenge_window`): at least one honest witness disagrees, so the",
              "market settles INVALID. Nothing is forfeited."
            ],
            "type": "bool"
          },
          {
            "name": "challenger",
            "type": "pubkey"
          },
          {
            "name": "challengedTs",
            "type": "i64"
          },
          {
            "name": "challengeSource",
            "docs": [
              "Which listed source the challenge's readings came from."
            ],
            "type": "u8"
          },
          {
            "name": "challengeSightings",
            "type": {
              "vec": {
                "defined": {
                  "name": "witnessSighting"
                }
              }
            }
          },
          {
            "name": "completedTs",
            "docs": [
              "Appended (older records read it as zero): when enough sources had shown",
              "the claim."
            ],
            "type": "i64"
          }
        ]
      }
    },
    {
      "name": "webProven",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "source",
            "docs": [
              "Which listed source this evidence read."
            ],
            "type": "u8"
          },
          {
            "name": "url",
            "type": "string"
          },
          {
            "name": "fetchedAt",
            "type": "i64"
          },
          {
            "name": "contentSha256",
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "extracted",
            "type": "string"
          },
          {
            "name": "signers",
            "type": {
              "vec": {
                "array": [
                  "u8",
                  20
                ]
              }
            }
          },
          {
            "name": "by",
            "type": "pubkey"
          },
          {
            "name": "complete",
            "docs": [
              "Enough sources have now shown the claim; the challenge window started."
            ],
            "type": "bool"
          }
        ]
      }
    },
    {
      "name": "webSource",
      "docs": [
        "Public integrity record of a web source (one per host), moved only by",
        "witness-signed evidence."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "host",
            "type": "string"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "proofs",
            "docs": [
              "Markets settled YES by proofs from this source."
            ],
            "type": "u64"
          },
          {
            "name": "sightings",
            "docs": [
              "Reported witness sightings, indexed by `web_result::*` (index 0 unused)."
            ],
            "type": {
              "array": [
                "u64",
                5
              ]
            }
          },
          {
            "name": "disagreements",
            "docs": [
              "Claims on this source that f + 1 listed witnesses contradicted."
            ],
            "type": "u64"
          },
          {
            "name": "retractions",
            "docs": [
              "After a market settled YES, a witness later found the value gone or changed."
            ],
            "type": "u64"
          },
          {
            "name": "firstSeenSlot",
            "type": "u64"
          },
          {
            "name": "lastSeenSlot",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "webStatement",
      "docs": [
        "What a witness signs: the exact request, what it found and when."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "version",
            "type": "u8"
          },
          {
            "name": "url",
            "type": "string"
          },
          {
            "name": "check",
            "type": {
              "defined": {
                "name": "webCheck"
              }
            }
          },
          {
            "name": "fetchedAt",
            "docs": [
              "Unix time the witness fetched the page."
            ],
            "type": "i64"
          },
          {
            "name": "httpStatus",
            "type": "u16"
          },
          {
            "name": "contentSha256",
            "docs": [
              "SHA-256 of the response body."
            ],
            "type": {
              "array": [
                "u8",
                32
              ]
            }
          },
          {
            "name": "extracted",
            "docs": [
              "The value found (JSON checks) or the matched text (text checks)."
            ],
            "type": "string"
          },
          {
            "name": "result",
            "docs": [
              "One of `web_result::*`. Only HOLDS can settle a market YES."
            ],
            "type": "u8"
          }
        ]
      }
    },
    {
      "name": "witness",
      "docs": [
        "A registered witness: anyone can run one. Its record is public reputation."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "address",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "operator",
            "type": "pubkey"
          },
          {
            "name": "bump",
            "type": "u8"
          },
          {
            "name": "name",
            "type": "string"
          },
          {
            "name": "endpoint",
            "type": "string"
          },
          {
            "name": "stake",
            "docs": [
              "Lamports staked (held by this account on top of its rent)."
            ],
            "type": "u64"
          },
          {
            "name": "registeredSlot",
            "type": "u64"
          },
          {
            "name": "unbondAtSlot",
            "docs": [
              "Non-zero once the operator asked to withdraw: the witness can't be",
              "listed in new markets, and the stake unlocks at this slot (and not",
              "before `obligations_until`)."
            ],
            "type": "u64"
          },
          {
            "name": "slashed",
            "type": "bool"
          },
          {
            "name": "attestations",
            "docs": [
              "Readings it signed that were posted as evidence (claims and",
              "challenges), whatever the market's eventual outcome."
            ],
            "type": "u64"
          },
          {
            "name": "lastAttestedSlot",
            "type": "u64"
          },
          {
            "name": "obligationsUntil",
            "docs": [
              "The latest moment a market listing this witness may still need its",
              "evidence (close + grace + re-check). Its stake can't be withdrawn",
              "before then, and it keeps counting as a witness for those markets",
              "even while unbonding."
            ],
            "type": "i64"
          },
          {
            "name": "maxObligationSecs",
            "docs": [
              "The furthest ahead (seconds from now) this witness's operator lets a",
              "new market tie up its stake. Markets that would need it longer can't",
              "list it: nobody can lock a witness's stake without its consent."
            ],
            "type": "u32"
          }
        ]
      }
    },
    {
      "name": "witnessPaid",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "market",
            "type": "pubkey"
          },
          {
            "name": "address",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "result",
            "type": "u8"
          },
          {
            "name": "amount",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "witnessRegistered",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "witness",
            "type": "pubkey"
          },
          {
            "name": "address",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "operator",
            "type": "pubkey"
          },
          {
            "name": "stake",
            "type": "u64"
          }
        ]
      }
    },
    {
      "name": "witnessSighting",
      "docs": [
        "One witness's part of a settled proof (stored without the signature bytes'",
        "interpretation: anyone can re-verify them from the market's rule)."
      ],
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "address",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "sighting",
            "type": {
              "defined": {
                "name": "sighting"
              }
            }
          }
        ]
      }
    },
    {
      "name": "witnessSlashed",
      "type": {
        "kind": "struct",
        "fields": [
          {
            "name": "witness",
            "type": "pubkey"
          },
          {
            "name": "address",
            "type": {
              "array": [
                "u8",
                20
              ]
            }
          },
          {
            "name": "reporter",
            "type": "pubkey"
          },
          {
            "name": "reward",
            "type": "u64"
          },
          {
            "name": "burned",
            "type": "u64"
          }
        ]
      }
    }
  ]
};
