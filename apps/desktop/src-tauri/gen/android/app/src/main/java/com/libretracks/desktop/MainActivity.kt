package com.libretracks.desktop

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.Uri
import android.os.Bundle
import android.provider.DocumentsContract
import android.util.Log
import android.view.WindowManager
import android.webkit.MimeTypeMap
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsAnimationCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.File

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // tao starts the Rust app (a second main thread, a second Tauri app) on
    // every onCreate. A second activity in the same process means the first
    // one was destroyed and its process is on its way out: Play reported the
    // resulting panic in WryActivity.create and an abort in __start_app.
    // Start over in a fresh process instead. Before super, so nothing native
    // runs twice; killProcess does not return.
    if (rustStarted) {
      Log.w("LTActivity", "segunda actividad en el mismo proceso; relanzando")
      // The same intent, so a file opened from another app is not lost.
      val relaunch = intent?.let { Intent(it) }
        ?: packageManager.getLaunchIntentForPackage(packageName)
      relaunch?.let {
        it.setClass(this, MainActivity::class.java)
        it.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        startActivity(it)
      }
      android.os.Process.killProcess(android.os.Process.myPid())
      return
    }
    rustStarted = true
    enableEdgeToEdge()
    // Before super: Tauri starts the Rust side from there, and the video
    // output looks for this Activity to put its Presentation on.
    VideoOutputBridge.attach(this)
    super.onCreate(savedInstanceState)

    hideSystemBars()

    // The show must go on: never let the device sleep mid-performance while
    // LibreTracks is in the foreground.
    window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)

    // Foreground media service + audio focus so playback survives the screen
    // turning off or the user switching apps. Lives for the whole app run;
    // see AudioPlaybackService for the rationale.
    ContextCompat.startForegroundService(
      this,
      Intent(this, AudioPlaybackService::class.java),
    )

    installBundledAssets()
    registerStorageVolumeReceiver()
  }

  // ── Volumenes que aparecen y desaparecen ─────────────────────────────────
  //
  // Una microSD que se inserta o un pendrive por OTG que se enchufa (o se
  // quitan) con la app abierta. Sin esto, Ajustes y "Tus sesiones" seguian
  // con la lista del arranque hasta que el usuario volvia a entrar. Son
  // broadcasts del sistema que cualquier app recibe sin pedir permiso.
  //
  // Registrado en la Activity y no en el manifiesto: desde Android 8 los
  // broadcasts implicitos no despiertan receptores del manifiesto, y solo
  // interesa mientras la app esta abierta.
  private var storageVolumeReceiver: BroadcastReceiver? = null

  private fun registerStorageVolumeReceiver() {
    val receiver = object : BroadcastReceiver() {
      override fun onReceive(context: Context, intent: Intent) {
        Log.i("LTStorage", "volumen: ${intent.action} ${intent.data}")
        try {
          nativeOnStorageVolumesChanged()
        } catch (error: UnsatisfiedLinkError) {
          Log.w("LTStorage", "libreria nativa no cargada: ${error.message}")
        }
      }
    }
    val filter = IntentFilter().apply {
      addAction(Intent.ACTION_MEDIA_MOUNTED)
      addAction(Intent.ACTION_MEDIA_UNMOUNTED)
      addAction(Intent.ACTION_MEDIA_REMOVED)
      addAction(Intent.ACTION_MEDIA_BAD_REMOVAL)
      addAction(Intent.ACTION_MEDIA_EJECT)
      // Estos broadcasts llevan la ruta del volumen como dato `file://`: sin
      // declarar el esquema, el filtro no los deja pasar.
      addDataScheme("file")
    }
    registerReceiver(receiver, filter)
    storageVolumeReceiver = receiver
  }

  private external fun nativeOnStorageVolumesChanged()

  // A dead WebView renderer would otherwise abort the whole app; see
  // RendererGoneGuard.
  override fun onWebViewCreate(webView: android.webkit.WebView) {
    super.onWebViewCreate(webView)
    RendererGoneGuard.install(this, webView)
    installBackHandler(webView)
    installKeyboardReporter(webView)
  }

  // ── Botón atrás ──────────────────────────────────────────────────────────
  //
  // El de WryActivity solo sabe navegar el historial del WebView o salir. La
  // página cerraba sus overlays con entradas de historial de mentira, pero
  // Chromium se salta las que no nacen de un gesto del usuario y atrás
  // acababa cerrando la app con un panel delante. Ahora se le pregunta a la
  // página (window.__ltHandleBack, en AndroidBackGuard.tsx): true = la página
  // la gastó; si no, lo de siempre.
  override val handleBackNavigation: Boolean
    get() = false

  // Full screen, the WebView is told nothing about the on-screen keyboard; the
  // page lifts its dialogs with this (mobile/keepFieldAboveKeyboard.ts).
  private fun installKeyboardReporter(webView: android.webkit.WebView) {
    var reported = 0
    val report = {
      val ime = ViewCompat.getRootWindowInsets(webView)
        ?.getInsets(WindowInsetsCompat.Type.ime())?.bottom ?: 0
      if (ime != reported) {
        reported = ime
        val cssPx = ime / resources.displayMetrics.density
        webView.evaluateJavascript(
          "window.__ltKeyboardHeight=$cssPx;window.dispatchEvent(new Event('lt-keyboard'))",
          null,
        )
      }
    }
    ViewCompat.setWindowInsetsAnimationCallback(
      window.decorView,
      object : WindowInsetsAnimationCompat.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
        override fun onProgress(
          insets: WindowInsetsCompat,
          runningAnimations: MutableList<WindowInsetsAnimationCompat>,
        ) = insets

        override fun onEnd(animation: WindowInsetsAnimationCompat) = report()
      },
    )
    // Without animations (battery saver, accessibility) only the layout says it.
    webView.viewTreeObserver.addOnGlobalLayoutListener { report() }
  }

  private fun installBackHandler(webView: android.webkit.WebView) {
    val callback = object : androidx.activity.OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        webView.evaluateJavascript(
          "(function(){try{return !!(window.__ltHandleBack && window.__ltHandleBack() === true);}catch(e){return false;}})()",
        ) { result ->
          if (result == "true") return@evaluateJavascript
          if (webView.canGoBack()) {
            webView.goBack()
            return@evaluateJavascript
          }
          isEnabled = false
          onBackPressedDispatcher.onBackPressed()
          isEnabled = true
        }
      }
    }
    onBackPressedDispatcher.addCallback(this, callback)
  }

  // Android warns before it kills. Ignoring that warning is how importing a
  // 2 GB .ltset ended with the system killing ~40 other processes and
  // restarting system_server; see docs/plans/completed/android-low-end/.
  //
  // Straight to native rather than through the WebView: under real pressure the
  // WebView process is itself a kill candidate, so a warning that has to travel
  // through it is a warning we may never receive. The native side keeps each
  // playing source's read-ahead window, so this never silences a performance.
  override fun onTrimMemory(level: Int) {
    super.onTrimMemory(level)
    notifyNativeMemoryPressure(level)
  }

  override fun onLowMemory() {
    super.onLowMemory()
    notifyNativeMemoryPressure(TRIM_MEMORY_COMPLETE)
  }

  private fun notifyNativeMemoryPressure(level: Int) {
    try {
      val freed = nativeOnTrimMemory(level)
      Log.i("LTMemory", "onTrimMemory(level=$level) released $freed bytes")
    } catch (error: UnsatisfiedLinkError) {
      // The Rust library may not be loaded yet (very early in startup) — there
      // is nothing cached to release in that case anyway.
      Log.w("LTMemory", "memory pressure before the native library: ${error.message}")
    }
  }

  // Whether the transport is running is decided on the native side, which owns
  // the answer; asking Kotlin would mean keeping a second copy of that state in
  // sync for no benefit.
  private external fun nativeOnTrimMemory(level: Int): Long

  // On screen or not. The engine uses it to suspend the output stream when
  // the app sits idle in the background: a running AAudio stream holds the
  // system's wakelock, so the phone could never sleep while we lived (see
  // audio/idle_suspend.rs). Straight to native, not through the WebView, for
  // the same reason as onTrimMemory.
  override fun onStart() {
    super.onStart()
    notifyNativeVisibility(true)
    VideoOutputBridge.onActivityVisible(true)
  }

  override fun onStop() {
    notifyNativeVisibility(false)
    VideoOutputBridge.onActivityVisible(false)
    super.onStop()
  }

  private fun notifyNativeVisibility(visible: Boolean) {
    try {
      nativeOnAppVisibilityChanged(visible)
    } catch (error: UnsatisfiedLinkError) {
      // Very early in startup: nothing is running yet, and onStart fires
      // again once it is.
      Log.w("LTVisibility", "visibility before the native library: ${error.message}")
    }
  }

  private external fun nativeOnAppVisibilityChanged(visible: Boolean)

  // Bundled asset folders ship inside the APK (assets/<name>/), but the native
  // decoder needs fopen-able paths and Tauri's resource bundler doesn't ship
  // `resources` on Android. Copy each one to filesDir/<name> when the install
  // changes so the Rust side can point at a real directory.
  //
  //   voices - the voice-guide WAV bank (~33 MB)
  //   demo   - the bundled demo set: session document + recorded stems (~7 MB),
  //            which is what makes a first run, and an App Store review, show
  //            something instead of an empty timeline.
  //
  // Keyed by lastUpdateTime (not versionCode) so re-installing a build that
  // changed an asset without bumping the version still refreshes it. Runs off
  // the UI thread.
  private fun installBundledAssets() {
    Thread {
      val version = try {
        packageManager.getPackageInfo(packageName, 0).lastUpdateTime.toString()
      } catch (e: Exception) {
        Log.e("LTAssets", "could not read the install stamp", e)
        return@Thread
      }
      // Independent per folder on purpose: a failure copying the 33 MB voice
      // bank must not cost the user the 7 MB demo, or the other way round.
      // video: the test pattern and the calibration flash (plan video-mobile).
      for (name in listOf("voices", "demo", "video")) {
        try {
          val dest = File(filesDir, name)
          val stamp = File(filesDir, "$name/.version")
          if (dest.isDirectory && stamp.isFile && stamp.readText() == version) {
            continue
          }
          dest.deleteRecursively()
          copyAssetDir(name, dest)
          stamp.writeText(version)
          Log.i("LTAssets", "$name assets installed to ${dest.absolutePath}")
        } catch (e: Exception) {
          Log.e("LTAssets", "failed to install $name assets", e)
        }
      }
    }.start()
  }

  private fun copyAssetDir(assetPath: String, destDir: File) {
    val entries = assets.list(assetPath) ?: emptyArray()
    if (entries.isEmpty()) {
      // A leaf (file): copy its bytes.
      destDir.parentFile?.mkdirs()
      assets.open(assetPath).use { input ->
        destDir.outputStream().use { output -> input.copyTo(output) }
      }
      return
    }
    destDir.mkdirs()
    for (entry in entries) {
      copyAssetDir("$assetPath/$entry", File(destDir, entry))
    }
  }

  // ── Selector de audio con permiso PERSISTIBLE ────────────────────────────
  //
  // Por que no vale el de tauri-plugin-dialog: abre con ACTION_GET_CONTENT
  // (lo dice su propio fuente, con un "TODO: ACTION_OPEN_DOCUMENT ??" al
  // lado). Un URI de GET_CONTENT lleva un permiso TEMPORAL atado a la tarea:
  // `takePersistableUriPermission` sobre el lanza SecurityException, y al
  // reiniciar el proceso la app deja de poder leer el fichero.
  //
  // Para importar POR REFERENCIA hace falta lo contrario: un permiso que
  // sobreviva al reinicio del telefono. Eso es ACTION_OPEN_DOCUMENT con
  // FLAG_GRANT_PERSISTABLE_URI_PERMISSION, y despues tomarlo de verdad. Es el
  // equivalente exacto de los marcadores de seguridad que ya hace iOS en
  // IosFolderPickerPlugin.swift (`retainAccess` / `restoreBookmarks`).
  //
  // Vive en MainActivity y no en un plugin de Tauri porque el resultado llega
  // por onActivityResult, que es de la Activity, y porque el repo ya tiene el
  // camino Kotlin -> Rust montado (ver nativeOnTrimMemory).
  fun pickPersistableAudioDocuments() {
    // SAF filtra por MIME y los proveedores publican audio con tipos que una
    // lista nuestra no acertaria; se acepta todo y valida el importador.
    openPersistableDocuments("*/*")
  }

  // Videos para copiar a la sesion (plan video-mobile, paso 08 §3). El
  // selector de DOCUMENTOS y no el de fotos: el de fotos solo ve la galeria y
  // oculta el nombre real del fichero ("32.mp4"); este llega a Descargas, un
  // pendrive o Drive y conserva "ensayo.mp4". El resultado vuelve por el
  // mismo camino que el del audio.
  fun pickVideoDocuments() {
    openPersistableDocuments("video/*")
  }

  private fun openPersistableDocuments(mime: String) {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      type = mime
      putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
      addFlags(
        Intent.FLAG_GRANT_READ_URI_PERMISSION or
          Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
      )
    }
    try {
      startActivityForResult(intent, REQUEST_PICK_PERSISTABLE_AUDIO)
    } catch (error: Exception) {
      Log.e("LTPick", "no se pudo abrir el selector", error)
      deliverPickedDocuments(emptyArray())
    }
  }

  // Orientación pedida por el frontend (OrientationBridge: 0 horizontal,
  // 1 vertical, 2 libre). Lo llama Rust (platform/android_orientation.rs) como
  // método de instancia para no cargar OrientationBridge desde un hilo nativo.
  fun setScreenOrientation(mode: Int) {
    OrientationBridge.set(this, mode)
  }

  // Hoja de valoración de Google Play (StoreReviewBridge). Lo llama Rust
  // (platform/android_store_review.rs) solo con el audio parado.
  fun requestStoreReview() {
    StoreReviewBridge.request(this)
  }

  // "Guardar como" del sistema con el tipo MIME del fichero.
  //
  // tauri-plugin-dialog crea el documento siempre como "*/*". Con eso el
  // proveedor no reconoce la extension como tal: al chocar con un fichero del
  // mismo nombre anade el sufijo detras de todo ("mezcla.wav (1)"), y el
  // fichero deja de ser audio para la galeria y los reproductores. Con el MIME
  // real ("audio/x-wav") el proveedor separa nombre y extension y queda
  // "mezcla (1).wav". Solo para extensiones que Android conoce: para el resto
  // (.ltpkg, .ltset) no hay MIME mejor que el generico y Rust usa el dialogo
  // de siempre.
  fun createDocument(fileName: String) {
    val extension = fileName.substringAfterLast('.', "").lowercase()
    val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension)
    if (mime == null) {
      deliverCreatedDocument(UNKNOWN_MIME)
      return
    }
    val intent = Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
      addCategory(Intent.CATEGORY_OPENABLE)
      type = mime
      putExtra(Intent.EXTRA_TITLE, fileName)
    }
    try {
      startActivityForResult(intent, REQUEST_CREATE_DOCUMENT)
    } catch (error: Exception) {
      Log.e("LTSave", "no se pudo abrir el dialogo de guardar", error)
      deliverCreatedDocument("")
    }
  }

  /** Devuelve el URI creado al lado Rust, que espera en un canal: "" es
   *  "cancelado" y UNKNOWN_MIME "extension sin MIME, usa el dialogo generico". */
  private fun deliverCreatedDocument(uri: String) {
    try {
      nativeOnDocumentCreated(uri)
    } catch (error: UnsatisfiedLinkError) {
      Log.e("LTSave", "libreria nativa no cargada", error)
    }
  }

  private external fun nativeOnDocumentCreated(uri: String)

  override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
    if (requestCode == REQUEST_CREATE_DOCUMENT) {
      val uri = if (resultCode == RESULT_OK) data?.data?.toString() ?: "" else ""
      deliverCreatedDocument(uri)
      return
    }
    if (requestCode == REQUEST_PICK_LIBRARY_TREE) {
      val tree = if (resultCode == RESULT_OK) data?.data else null
      var taken = ""
      if (tree != null) {
        // Sin permiso persistible el lugar dejaria de leerse al reiniciar:
        // mejor no devolverlo.
        try {
          contentResolver.takePersistableUriPermission(
            tree,
            Intent.FLAG_GRANT_READ_URI_PERMISSION
          )
          taken = tree.toString()
        } catch (error: SecurityException) {
          Log.w("LTTree", "sin permiso persistible para $tree: ${error.message}")
        }
      }
      deliverLibraryTree(taken)
      return
    }
    if (requestCode != REQUEST_PICK_PERSISTABLE_AUDIO) {
      super.onActivityResult(requestCode, resultCode, data)
      return
    }
    val uris = mutableListOf<Uri>()
    data?.clipData?.let { clip ->
      for (index in 0 until clip.itemCount) uris.add(clip.getItemAt(index).uri)
    }
    if (uris.isEmpty()) data?.data?.let { uris.add(it) }

    val taken = mutableListOf<String>()
    for (uri in uris) {
      // ESTA es la linea que hace que la referencia sobreviva al reinicio. Si
      // falla, el URI no sirve para referenciar y es mejor no devolverlo: el
      // llamante cae al camino de copia de siempre en vez de crear una sesion
      // que dejara de sonar manana.
      try {
        contentResolver.takePersistableUriPermission(
          uri,
          Intent.FLAG_GRANT_READ_URI_PERMISSION
        )
        taken.add(uri.toString())
      } catch (error: SecurityException) {
        Log.w("LTPick", "sin permiso persistible para $uri: ${error.message}")
      }
    }
    deliverPickedDocuments(taken.toTypedArray())
  }

  /** Devuelve el resultado al lado Rust, que espera en un canal. */
  private fun deliverPickedDocuments(uris: Array<String>) {
    try {
      nativeOnAudioDocumentsPicked(uris)
    } catch (error: UnsatisfiedLinkError) {
      Log.e("LTPick", "libreria nativa no cargada", error)
    }
  }

  private external fun nativeOnAudioDocumentsPicked(uris: Array<String>)

  // ── Carpetas de la biblioteca (plan next-release, paso 12) ───────────────
  //
  // La biblioteca de carpetas guarda carpetas del usuario ("lugares") para
  // navegar por ellas. Android no da rutas: da un ARBOL del Storage Access
  // Framework. ACTION_OPEN_DOCUMENT_TREE con permiso persistible sobre el
  // arbol: un permiso por lugar, que cubre la lectura de todo lo que cuelga de
  // el (nunca uno por fichero: Android limita cuantos guarda una app).
  fun pickLibraryTree() {
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT_TREE).apply {
      addFlags(
        Intent.FLAG_GRANT_READ_URI_PERMISSION or
          Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION
      )
    }
    try {
      startActivityForResult(intent, REQUEST_PICK_LIBRARY_TREE)
    } catch (error: Exception) {
      Log.e("LTTree", "no se pudo abrir el selector de carpetas", error)
      deliverLibraryTree("")
    }
  }

  /** Hijos de una carpeta de un arbol elegido, en plano:
   *  [nombre, uri, mime, nombre, uri, mime, ...]. Un nivel, sin recorrer. */
  fun listLibraryTree(folderUri: String): Array<String> {
    val uri = Uri.parse(folderUri)
    val out = mutableListOf<String>()
    try {
      // La raiz del arbol no lleva id de documento propio; una subcarpeta si.
      val documentId =
        if (DocumentsContract.isDocumentUri(this, uri)) DocumentsContract.getDocumentId(uri)
        else DocumentsContract.getTreeDocumentId(uri)
      val children = DocumentsContract.buildChildDocumentsUriUsingTree(uri, documentId)
      val projection = arrayOf(
        DocumentsContract.Document.COLUMN_DOCUMENT_ID,
        DocumentsContract.Document.COLUMN_DISPLAY_NAME,
        DocumentsContract.Document.COLUMN_MIME_TYPE,
      )
      contentResolver.query(children, projection, null, null, null)?.use { cursor ->
        while (cursor.moveToNext()) {
          val childId = cursor.getString(0) ?: continue
          val name = cursor.getString(1) ?: continue
          out.add(name)
          out.add(DocumentsContract.buildDocumentUriUsingTree(uri, childId).toString())
          out.add(cursor.getString(2) ?: "")
        }
      }
    } catch (error: Exception) {
      // Rust lo trata como "carpeta no disponible" (se desmonto la microSD,
      // se revoco el permiso...): mejor eso que tumbar la app.
      Log.w("LTTree", "no se pudo listar $folderUri: ${error.message}")
      return arrayOf("!error", error.message ?: "", "")
    }
    return out.toTypedArray()
  }

  /** Arboles con permiso persistible: los lugares de la biblioteca. */
  fun heldLibraryTrees(): Array<String> =
    contentResolver.persistedUriPermissions.map { it.uri.toString() }.toTypedArray()

  /** Quitar un lugar: suelta su permiso persistible para no acumularlos. */
  fun releaseLibraryTree(treeUri: String) {
    try {
      contentResolver.releasePersistableUriPermission(
        Uri.parse(treeUri),
        Intent.FLAG_GRANT_READ_URI_PERMISSION
      )
    } catch (error: Exception) {
      Log.w("LTTree", "no se pudo soltar el permiso de $treeUri: ${error.message}")
    }
  }

  private fun deliverLibraryTree(uri: String) {
    try {
      nativeOnLibraryTreePicked(uri)
    } catch (error: UnsatisfiedLinkError) {
      Log.e("LTTree", "libreria nativa no cargada", error)
    }
  }

  private external fun nativeOnLibraryTreePicked(uri: String)

  override fun onDestroy() {
    storageVolumeReceiver?.let { receiver ->
      try {
        unregisterReceiver(receiver)
      } catch (error: IllegalArgumentException) {
        // Ya no estaba registrado; nada que soltar.
      }
    }
    storageVolumeReceiver = null
    VideoOutputBridge.detach(this)
    stopService(Intent(this, AudioPlaybackService::class.java))
    super.onDestroy()
  }

  // Some OEM skins (ColorOS on the Oppo A5 test device) drop the immersive
  // state whenever the window regains focus — after the transient bars, a
  // notification shade pull, or app switching — leaving the status bar
  // permanently drawn OVER the app's top controls and stealing their taps.
  // Re-asserting on every focus gain is the documented pattern.
  override fun onWindowFocusChanged(hasFocus: Boolean) {
    super.onWindowFocusChanged(hasFocus)
    if (hasFocus) {
      hideSystemBars()
    }
  }

  // Immersive fullscreen: with edge-to-edge the WebView draws under the
  // status bar, whose overlay also STEALS the touches in that strip — the
  // app's top bar (transport buttons) sat exactly there and was untappable.
  // A live-performance DAW wants the whole screen anyway, so hide the system
  // bars; swipe from the edge reveals them transiently.
  private fun hideSystemBars() {
    val controller = WindowCompat.getInsetsController(window, window.decorView)
    controller.systemBarsBehavior =
      WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
    controller.hide(WindowInsetsCompat.Type.systemBars())
  }

  companion object {
    // Per process: set once the first onCreate has started the Rust side.
    @Volatile private var rustStarted = false
    private const val REQUEST_PICK_PERSISTABLE_AUDIO = 0x4C54
    private const val REQUEST_CREATE_DOCUMENT = 0x4C55
    private const val REQUEST_PICK_LIBRARY_TREE = 0x4C56
    // Tiene que coincidir con UNKNOWN_MIME en android_create_document.rs.
    private const val UNKNOWN_MIME = "!unknown-mime"
  }
}
