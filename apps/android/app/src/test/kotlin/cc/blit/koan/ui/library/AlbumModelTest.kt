package cc.blit.koan.ui.library

import cc.blit.koan.ffi.AlbumInfo
import cc.blit.koan.ffi.AlbumPage
import cc.blit.koan.ffi.Gathered
import cc.blit.koan.ui.Read
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class AlbumModelTest {
    private val dispatcher = StandardTestDispatcher()
    private val library = MutableStateFlow(0L)
    private val gone = AlbumPage(null, emptyList())

    private val nothing = Gathers<AlbumInfo>(
        held = { null },
        fetch = { null },
        refresh = { null },
        says = { true },
        mark = { 0 },
        gathered = { Gathered(reviews = emptyList(), pictures = emptyList(), controversies = emptyList(), complete = true) },
        moved = { _, _ -> },
    )

    @Before fun setUp() = Dispatchers.setMain(dispatcher)

    @After fun tearDown() = Dispatchers.resetMain()

    @Test
    fun aFailedReadSaysSoAndTryAgainReadsAgain() = runTest(dispatcher) {
        var failing = true
        val model = AlbumModel({ if (failing) error("database is locked") else gone }, library, nothing)
        backgroundScope.launch { model.page.state.collect {} }
        assertEquals(Read.Reading, model.page.state.value)
        advanceUntilIdle()
        assertEquals(Read.Failed("database is locked"), model.page.state.value)
        failing = false
        model.page.retry()
        advanceUntilIdle()
        assertEquals(Read.Done(gone), model.page.state.value)
    }

    @Test
    fun aFailedReadAgainKeepsWhatWasReadAndSaysWhy() = runTest(dispatcher) {
        var failing = false
        val model = AlbumModel({ if (failing) error("database is locked") else gone }, library, nothing)
        backgroundScope.launch { model.page.state.collect {} }
        advanceUntilIdle()
        failing = true
        library.value = 1
        advanceUntilIdle()
        assertEquals(Read.Done(gone, stale = "database is locked"), model.page.state.value)
        failing = false
        model.page.retry()
        advanceUntilIdle()
        assertEquals(Read.Done(gone), model.page.state.value)
    }

    @Test
    fun theLibraryMovingReadsAgain() = runTest(dispatcher) {
        var reads = 0
        val model = AlbumModel({ reads++; gone }, library, nothing)
        backgroundScope.launch { model.page.state.collect {} }
        advanceUntilIdle()
        library.value = 1
        advanceUntilIdle()
        assertEquals(2, reads)
    }
}
