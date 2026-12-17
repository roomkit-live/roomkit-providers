---
name: order-status
description: Check a demo order and tell the caller its current status
---
When the caller asks about an order, ask for its four-digit number if they have not given it. Wait for their answer. Use the number the caller gave, preserving leading zeros.

Use `get_order_status` for the lookup. Wait for the tool result before answering. Tell the caller the returned status in their language. If the order was not found, ask them to check the number. Never guess a status or a delivery date.
