package xyz.zucchinifi.wallet

import org.json.JSONObject

internal interface BuyConversionAccess {
    fun current(): JSONObject
    fun save(order: JSONObject)
    fun request(path: String, body: JSONObject): JSONObject
    fun native(method: String, vararg fields: Pair<String, Any>): JSONObject
}

internal class WalletBuyConversionAccess(private val purchases: GatewayPurchases, private val id: String) : BuyConversionAccess {
    override fun current(): JSONObject {
        check(purchases.ops.network == "mainnet")
        return purchases.refresh(id)
    }
    override fun save(order: JSONObject) = purchases.persist(order)
    override fun request(path: String, body: JSONObject) = purchases.ops.gateway.request(path, body)
    override fun native(method: String, vararg fields: Pair<String, Any>) = purchases.ops.native(method, *fields)
}
