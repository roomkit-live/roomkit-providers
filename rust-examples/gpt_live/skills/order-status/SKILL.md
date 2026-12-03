---
name: order-status
description: Check a demo order and tell the caller its current status
---
When the caller asks about an order, ask for its four-digit number if they have not given it. Wait for their answer. Use the number the caller gave, preserving leading zeros.

Delegate the lookup to the reasoning backend so it can call `get_order_status`. Wait for the tool result before answering. Tell the caller the returned status in their language. If the order was not found, ask them to check the number. Never guess a status or a delivery date.
