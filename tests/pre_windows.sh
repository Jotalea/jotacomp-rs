#!/usr/bin/env bash
# windows that exist before the compositor starts (initial query_tree scan); started
# sequentially so X's stacking order is deterministic (q above p)
"$TESTCLIENT" --class p,P --geometry 300x200+900+500 --color 808080 --lifetime-ms 15000 &
sleep 0.3
"$TESTCLIENT" --class q,Q --geometry 200x200+1000+550 --color 4040a0 --lifetime-ms 15000 &
sleep 0.5
