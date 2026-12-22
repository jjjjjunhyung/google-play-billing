package gpb.testapp;

import android.app.Activity;
import android.os.Bundle;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.android.billingclient.api.AcknowledgePurchaseParams;
import com.android.billingclient.api.BillingClient;
import com.android.billingclient.api.BillingClient.BillingResponseCode;
import com.android.billingclient.api.BillingClient.ProductType;
import com.android.billingclient.api.BillingClientStateListener;
import com.android.billingclient.api.BillingFlowParams;
import com.android.billingclient.api.BillingResult;
import com.android.billingclient.api.ConsumeParams;
import com.android.billingclient.api.PendingPurchasesParams;
import com.android.billingclient.api.ProductDetails;
import com.android.billingclient.api.Purchase;
import com.android.billingclient.api.QueryProductDetailsParams;
import com.android.billingclient.api.QueryPurchasesParams;
import com.android.billingclient.api.UnfetchedProduct;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * Buys the products whose IDs are typed in, and nothing else.
 *
 * By default it leaves a purchase as Google Play hands it over, neither
 * acknowledged nor consumed, so that a backend can do that. Google Play
 * refunds a test purchase that nobody acknowledges within a few minutes.
 */
public final class MainActivity extends Activity {
    private BillingClient billing;
    private EditText subscriptionIds;
    private EditText productIds;
    private CheckBox acknowledge;
    private CheckBox consume;
    private LinearLayout offers;
    private LinearLayout owned;
    private TextView log;
    /** Counts the times the products were loaded, so that only the latest answers show. */
    private int loads;
    /** Counts the lookups of what the account owns, so that only the latest one shows. */
    private int lookups;
    /** The IDs that were loaded as one-time products: only those can be consumed. */
    private final Set<String> oneTimeProducts = new HashSet<>();

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        setContentView(screen());
        billing = BillingClient.newBuilder(this)
                .setListener(this::onPurchasesUpdated)
                .enablePendingPurchases(PendingPurchasesParams.newBuilder()
                        .enableOneTimeProducts()
                        .enablePrepaidPlans()
                        .build())
                .enableAutoServiceReconnection()
                .build();
        billing.startConnection(new BillingClientStateListener() {
            @Override
            public void onBillingSetupFinished(BillingResult result) {
                say("Connected to Google Play: " + describe(result));
                if (result.getResponseCode() == BillingResponseCode.OK) {
                    showPurchases();
                }
            }

            @Override
            public void onBillingServiceDisconnected() {
                say("Disconnected from Google Play. The library connects again by itself.");
            }
        });
    }

    @Override
    protected void onDestroy() {
        billing.endConnection();
        super.onDestroy();
    }

    private ScrollView screen() {
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        int gap = Math.round(16 * getResources().getDisplayMetrics().density);
        column.setPadding(gap, gap, gap, gap);

        subscriptionIds = field(column, "Subscription IDs", "premium");
        productIds = field(column, "One-time product IDs", "coins");
        acknowledge = check(column, "Acknowledge on this device");
        consume = check(column, "Consume one-time products on this device");
        button(column, "Load the products", this::loadProducts);
        offers = new LinearLayout(this);
        offers.setOrientation(LinearLayout.VERTICAL);
        column.addView(offers);
        button(column, "Show what this account owns", this::showPurchases);
        owned = new LinearLayout(this);
        owned.setOrientation(LinearLayout.VERTICAL);
        column.addView(owned);
        log = new TextView(this);
        log.setTextIsSelectable(true);
        column.addView(log);

        ScrollView scroll = new ScrollView(this);
        scroll.setFitsSystemWindows(true);
        scroll.addView(column);
        return scroll;
    }

    private EditText field(LinearLayout column, String label, String value) {
        TextView title = new TextView(this);
        title.setText(label);
        column.addView(title);
        EditText field = new EditText(this);
        field.setText(value);
        field.setSingleLine();
        column.addView(field);
        return field;
    }

    private CheckBox check(LinearLayout column, String label) {
        CheckBox box = new CheckBox(this);
        box.setText(label);
        column.addView(box);
        return box;
    }

    private void button(LinearLayout column, String label, Runnable action) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setText(label);
        button.setOnClickListener(view -> action.run());
        column.addView(button);
    }

    private void loadProducts() {
        offers.removeAllViews();
        oneTimeProducts.clear();
        oneTimeProducts.addAll(ids(productIds));
        int load = ++loads;
        query(load, ids(subscriptionIds), ProductType.SUBS);
        query(load, ids(productIds), ProductType.INAPP);
    }

    private static List<String> ids(EditText field) {
        List<String> ids = new ArrayList<>();
        for (String id : field.getText().toString().split("[,\\s]+")) {
            if (!id.isEmpty()) {
                ids.add(id);
            }
        }
        return ids;
    }

    private void query(int load, List<String> ids, String type) {
        if (ids.isEmpty()) {
            return;
        }
        // Stands where the buttons go until Google Play has answered.
        TextView progress = new TextView(this);
        progress.setText("Loading " + ids + " ...");
        offers.addView(progress);
        List<QueryProductDetailsParams.Product> products = new ArrayList<>();
        for (String id : ids) {
            products.add(QueryProductDetailsParams.Product.newBuilder()
                    .setProductId(id)
                    .setProductType(type)
                    .build());
        }
        QueryProductDetailsParams params =
                QueryProductDetailsParams.newBuilder().setProductList(products).build();
        billing.queryProductDetailsAsync(params, (result, found) -> runOnUiThread(() -> {
            // An answer to an earlier tap of the button: the list is no longer its own.
            if (load != loads) {
                return;
            }
            say("Products (" + type + "): " + describe(result));
            if (result.getResponseCode() != BillingResponseCode.OK) {
                progress.setText("Could not load " + ids + ": " + describe(result) + ". Try again.");
                return;
            }
            if (found.getProductDetailsList().isEmpty()) {
                progress.setText("Google Play sells none of " + ids + " to this account.");
            } else {
                offers.removeView(progress);
            }
            for (ProductDetails product : found.getProductDetailsList()) {
                showOffers(product);
            }
            for (UnfetchedProduct missing : found.getUnfetchedProductList()) {
                say("  not for sale: " + missing.getProductId()
                        + ", status " + missing.getStatusCode());
            }
        }));
    }

    private void showOffers(ProductDetails product) {
        String id = product.getProductId();
        if (ProductType.SUBS.equals(product.getProductType())) {
            List<ProductDetails.SubscriptionOfferDetails> plans = product.getSubscriptionOfferDetails();
            if (plans == null) {
                return;
            }
            for (ProductDetails.SubscriptionOfferDetails plan : plans) {
                String offer = plan.getOfferId() == null ? "" : ", offer " + plan.getOfferId();
                button(offers, "Subscribe to " + id + ": plan " + plan.getBasePlanId() + offer,
                        () -> buy(product, plan.getOfferToken()));
            }
            return;
        }
        List<ProductDetails.OneTimePurchaseOfferDetails> options =
                product.getOneTimePurchaseOfferDetailsList();
        if (options == null || options.isEmpty()) {
            button(offers, "Buy " + id, () -> buy(product, null));
            return;
        }
        for (ProductDetails.OneTimePurchaseOfferDetails option : options) {
            button(offers, "Buy " + id + " for " + option.getFormattedPrice(),
                    () -> buy(product, option.getOfferToken()));
        }
    }

    private void buy(ProductDetails product, String offerToken) {
        BillingFlowParams.ProductDetailsParams.Builder item =
                BillingFlowParams.ProductDetailsParams.newBuilder().setProductDetails(product);
        if (offerToken != null) {
            item.setOfferToken(offerToken);
        }
        // What a backend finds again in the purchase, as the IDs of the buyer.
        BillingFlowParams params = BillingFlowParams.newBuilder()
                .setProductDetailsParamsList(Collections.singletonList(item.build()))
                .setObfuscatedAccountId("test-account")
                .setObfuscatedProfileId("test-profile")
                .build();
        say("Purchase started: " + describe(billing.launchBillingFlow(this, params)));
    }

    private void onPurchasesUpdated(BillingResult result, List<Purchase> purchases) {
        runOnUiThread(() -> {
            say("Purchase finished: " + describe(result));
            if (purchases == null) {
                return;
            }
            for (Purchase purchase : purchases) {
                say("  " + describe(purchase));
                settle(purchase);
            }
        });
    }

    /** Acknowledges or consumes a purchase that was just made, if the boxes say so. */
    private void settle(Purchase purchase) {
        if (purchase.getPurchaseState() != Purchase.PurchaseState.PURCHASED) {
            return;
        }
        if (consume.isChecked() && oneTimeProducts.containsAll(products(purchase))) {
            consume(purchase);
        } else if (acknowledge.isChecked() && !purchase.isAcknowledged()) {
            acknowledge(purchase);
        }
    }

    private void acknowledge(Purchase purchase) {
        AcknowledgePurchaseParams params = AcknowledgePurchaseParams.newBuilder()
                .setPurchaseToken(purchase.getPurchaseToken())
                .build();
        billing.acknowledgePurchase(params, result ->
                say("Acknowledged on this device: " + describe(result)));
    }

    private void consume(Purchase purchase) {
        ConsumeParams params = ConsumeParams.newBuilder()
                .setPurchaseToken(purchase.getPurchaseToken())
                .build();
        billing.consumeAsync(params, (result, consumed) ->
                say("Consumed on this device: " + describe(result)));
    }

    /**
     * Lists what the account owns, with a button for what can still be done
     * to each purchase. A purchase that completed while the app was closed
     * only shows here.
     */
    private void showPurchases() {
        owned.removeAllViews();
        int lookup = ++lookups;
        for (String type : Arrays.asList(ProductType.SUBS, ProductType.INAPP)) {
            QueryPurchasesParams params =
                    QueryPurchasesParams.newBuilder().setProductType(type).build();
            billing.queryPurchasesAsync(params, (result, purchases) -> runOnUiThread(() -> {
                // An answer to an earlier tap of the button: the list is no longer its own.
                if (lookup != lookups) {
                    return;
                }
                say("Owned (" + type + "): " + describe(result) + ", " + purchases.size());
                for (Purchase purchase : purchases) {
                    say("  " + describe(purchase));
                    if (purchase.getPurchaseState() != Purchase.PurchaseState.PURCHASED) {
                        continue;
                    }
                    if (!purchase.isAcknowledged()) {
                        button(owned, "Acknowledge " + products(purchase),
                                () -> acknowledge(purchase));
                    }
                    if (ProductType.INAPP.equals(type)) {
                        button(owned, "Consume " + products(purchase), () -> consume(purchase));
                    }
                }
            }));
        }
    }

    private static String describe(BillingResult result) {
        String message = result.getDebugMessage();
        return "code " + result.getResponseCode() + (message.isEmpty() ? "" : " (" + message + ")");
    }

    private static String describe(Purchase purchase) {
        String state;
        switch (purchase.getPurchaseState()) {
            case Purchase.PurchaseState.PURCHASED:
                state = "purchased";
                break;
            case Purchase.PurchaseState.PENDING:
                state = "pending";
                break;
            default:
                state = "in an unspecified state";
        }
        return products(purchase) + " " + state
                + (purchase.isAcknowledged() ? ", acknowledged" : ", not acknowledged");
    }

    private static List<String> products(Purchase purchase) {
        List<String> ids = new ArrayList<>();
        for (Purchase.Product product : purchase.getProductsList()) {
            ids.add(product.getProductId());
        }
        return ids;
    }

    private void say(String line) {
        runOnUiThread(() -> log.setText(line + "\n" + log.getText()));
    }
}
